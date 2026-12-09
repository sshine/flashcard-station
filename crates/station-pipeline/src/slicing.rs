//! Chunking a paste, merging the slice replies, and repairing one the model
//! cut off.
//!
//! The slice prompt answers with one object per sentence, and a word array per
//! sentence, so its output grows linearly with the input: measured on
//! `deepseek-v4.1-flash`, 485/863/1,719/3,170 input characters produced
//! 1,449/2,793/5,149/8,763 output tokens, about 3.0 tokens per character (the
//! highest sample was 3.24). The budget here uses 3.25 and 7,000 tokens, which
//! is 85% of the gateway's 8,192-token default: a deployment that never raised
//! the cap still gets whole JSON, and the raised cap is headroom for the
//! repair path rather than a requirement.
//!
//! A reply that still runs out is not thrown away. The complete sentence
//! objects are kept and the partial object at the end is discarded; the input
//! those sentences cover is then asked for again. Chunking already keeps the
//! usual case whole, so this is the safety net, not the main path.

use std::collections::HashSet;

use serde::Deserialize;

use station_store::SlicedSentence;

use crate::{PipelineError, SliceOutcome, parse_json};

/// Measured output tokens per input character, times 100: 3.25.
///
/// The eight live samples above ranged 2.76–3.24; rounding up is the cheap
/// direction to be wrong in, because a chunk that is one sentence too small
/// costs a call while one that is too large costs a truncation and a repair.
pub(crate) const OUTPUT_TOKENS_PER_CHAR_X100: u64 = 325;

/// How much output one slice call may ask for. Below the gateway's 8,192
/// default on purpose; the model's own ceiling is much higher.
pub(crate) const OUTPUT_TOKEN_BUDGET: u64 = 7_000;

/// Input characters one slice call takes: 7,000 / 3.25 = 2,153.
pub(crate) const CHUNK_CHARS: usize =
    (OUTPUT_TOKEN_BUDGET * 100 / OUTPUT_TOKENS_PER_CHAR_X100) as usize;

/// The slice prompt's reply, as asked for.
#[derive(Debug, Deserialize)]
pub(crate) struct SlicedReply {
    pub(crate) contains_chinese: bool,
    #[serde(default)]
    pub(crate) sentences: Vec<SlicedSentenceRaw>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SlicedSentenceRaw {
    pub(crate) text: String,
    pub(crate) words: Vec<String>,
}

/// Splits a paste into pieces of at most [`CHUNK_CHARS`] characters.
pub(crate) fn chunks(text: &str) -> Vec<&str> {
    chunks_with(text, CHUNK_CHARS)
}

/// Splits a paste into pieces of at most `limit` characters, on line
/// boundaries where it can and on character boundaries where one line is
/// longer than a whole piece.
pub(crate) fn chunks_with(text: &str, limit: usize) -> Vec<&str> {
    let limit = limit.max(1);
    let mut pieces: Vec<(usize, usize, usize)> = Vec::new();
    let mut line_start = 0;
    for (index, character) in text.char_indices() {
        if character == '\n' {
            let end = index + character.len_utf8();
            split_long_line(text, line_start, end, limit, &mut pieces);
            line_start = end;
        }
    }
    if line_start < text.len() {
        split_long_line(text, line_start, text.len(), limit, &mut pieces);
    }

    let mut chunks = Vec::new();
    let mut current: Option<(usize, usize, usize)> = None;
    for (start, end, length) in pieces {
        match current {
            None => current = Some((start, end, length)),
            Some((chunk_start, _, chunk_length)) if chunk_length + length <= limit => {
                current = Some((chunk_start, end, chunk_length + length));
            }
            Some((chunk_start, chunk_end, _)) => {
                chunks.push(&text[chunk_start..chunk_end]);
                current = Some((start, end, length));
            }
        }
    }
    if let Some((start, end, _)) = current {
        chunks.push(&text[start..end]);
    }
    chunks
}

/// Adds one line to `pieces`, cutting it into character-boundary pieces when
/// it alone exceeds `limit`. The line's newline stays in its final piece.
fn split_long_line(
    text: &str,
    start: usize,
    end: usize,
    limit: usize,
    pieces: &mut Vec<(usize, usize, usize)>,
) {
    let line = &text[start..end];
    let length = line.chars().count();
    if length <= limit {
        pieces.push((start, end, length));
        return;
    }

    let mut piece_start = start;
    let mut piece_length = 0;
    for (offset, _) in line.char_indices() {
        if piece_length == limit {
            let piece_end = start + offset;
            pieces.push((piece_start, piece_end, piece_length));
            piece_start = piece_end;
            piece_length = 0;
        }
        piece_length += 1;
    }
    if piece_start < end {
        pieces.push((piece_start, end, text[piece_start..end].chars().count()));
    }
}

/// True when `text` has a Han character in any of the CJK blocks.
///
/// The question the slicer asks is coarse — "is there anything here to index?"
/// — so the exact block or extension does not matter; what matters is that an
/// English-only chunk is not mistaken for a reply that lost its sentences.
pub(crate) fn contains_han(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(character,
            '\u{3400}'..='\u{4DBF}'   // CJK Unified Ideographs Extension A
            | '\u{4E00}'..='\u{9FFF}' // CJK Unified Ideographs
            | '\u{F900}'..='\u{FAFF}' // CJK Compatibility Ideographs
            | '\u{20000}'..='\u{2A6DF}' // Extension B
            | '\u{2A700}'..='\u{2B73F}' // Extension C
            | '\u{2B740}'..='\u{2B81F}' // Extension D
            | '\u{2B820}'..='\u{2CEAF}' // Extension E
            | '\u{2CEB0}'..='\u{2EBEF}' // Extension F
            | '\u{30000}'..='\u{3134F}' // Extension G
            | '\u{31350}'..='\u{323AF}' // Extension H
        )
    })
}

/// Merges the replies of several chunks into one dump.
///
/// Sentences are deduplicated by their text across all chunks, which is what
/// keeps a repeated subtitle line from being indexed (and its words from
/// being looked up) twice. Words are not deduplicated here: the archive keys
/// its dictionary on hanzi, so one word has one row however often it occurs.
///
/// A sentence with no Han characters is not material for this service; it is
/// dropped even when the model included it in an otherwise Chinese chunk. The
/// dump is Chinese only, so a pure-English line neither becomes a sentence nor
/// makes an English-only paste look Chinese.
#[derive(Default)]
pub(crate) struct SliceMerge {
    any_chinese: bool,
    seen: HashSet<String>,
    sentences: Vec<SlicedSentence>,
}

impl SliceMerge {
    pub(crate) fn add(&mut self, parsed: SlicedReply) {
        if !parsed.contains_chinese {
            return;
        }
        for sentence in parsed.sentences {
            if !contains_han(&sentence.text) {
                continue;
            }
            self.any_chinese = true;
            if self.seen.insert(sentence.text.clone()) {
                self.sentences.push(SlicedSentence {
                    text: sentence.text,
                    words: sentence.words,
                });
            }
        }
    }

    pub(crate) fn finish(self) -> SliceOutcome {
        if self.any_chinese {
            SliceOutcome::Chinese(station_store::SlicedDump {
                sentences: self.sentences,
            })
        } else {
            SliceOutcome::NotChinese
        }
    }
}

/// Keeps the complete sentence objects from a reply that stops mid-object.
///
/// The schema is predictable — `{"contains_chinese": …, "sentences": [{…
/// }]}` — so closing the array and the root after the last complete sentence
/// object is enough. The partial object at the end is discarded, never
/// guessed at. `None` means the reply stopped before even one sentence object
/// was complete.
pub(crate) fn repair(reply: &str) -> Option<SlicedReply> {
    let reply = crate::without_fence(reply.trim());
    let mut in_string = false;
    let mut escaped = false;
    let mut complete_objects = Vec::new();
    for (index, character) in reply.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
        } else {
            match character {
                '"' => in_string = true,
                '}' => complete_objects.push(index),
                _ => {}
            }
        }
    }

    for index in complete_objects.into_iter().rev() {
        let mut fixed = String::with_capacity(index + 3);
        fixed.push_str(&reply[..=index]);
        fixed.push_str("]}");
        if let Ok(parsed) = serde_json::from_str(&fixed) {
            return Some(parsed);
        }
    }
    None
}

/// How much of `input` the recovered sentences cover: the byte just past the
/// last one found in order. Anything after it is the part the model still
/// owes, and the part the repair path re-asks for.
pub(crate) fn resume_offset(input: &str, sentences: &[SlicedSentenceRaw]) -> usize {
    let mut cursor = 0;
    for sentence in sentences {
        if sentence.text.is_empty() {
            continue;
        }
        if let Some(found) = input[cursor..].find(&sentence.text) {
            cursor += found + sentence.text.len();
        } else if let Some(found) = input.find(&sentence.text) {
            // A repeated line or a reply slightly out of order: take the
            // furthest place it can mean rather than rewinding the cursor.
            cursor = cursor.max(found + sentence.text.len());
        }
    }
    cursor
}

/// Parses a reply, or repairs one that ran out of output.
pub(crate) fn parse_or_repair(reply: &str) -> Result<Option<SlicedReply>, PipelineError> {
    match parse_json::<SlicedReply>(reply) {
        Ok(parsed) => Ok(Some(parsed)),
        Err(err) => {
            let truncated = matches!(
                &err,
                PipelineError::Unparseable { reason, .. } if reason.contains("EOF")
            );
            if truncated {
                Ok(repair(reply))
            } else {
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn the_chunk_size_is_the_measured_growth_under_the_budget() {
        assert_eq!(
            CHUNK_CHARS,
            (OUTPUT_TOKEN_BUDGET * 100 / OUTPUT_TOKENS_PER_CHAR_X100) as usize
        );
        assert_eq!(CHUNK_CHARS, 2_153);
    }

    #[test]
    fn chunks_respect_the_limit_and_keep_every_byte() {
        let text = "第一行\n第二行比較長一點\n第三行\n第四行\n第五行\n";
        let pieces = chunks_with(text, 12);
        assert!(pieces.len() > 1, "{pieces:?}");
        assert!(pieces.iter().all(|piece| piece.chars().count() <= 12));
        assert_eq!(pieces.concat(), text);
    }

    #[test]
    fn chunks_do_not_cut_a_line_that_fits() {
        let text = "一\n二\n三\n四\n";
        let pieces = chunks_with(text, 4);
        for piece in &pieces[..pieces.len() - 1] {
            assert!(piece.ends_with('\n'), "{piece:?}");
        }
        assert_eq!(pieces.concat(), text);
    }

    #[test]
    fn a_line_longer_than_a_chunk_is_cut_on_character_boundaries() {
        let text = "中文很長的一個句子".repeat(5);
        let pieces = chunks_with(&text, 7);
        assert!(pieces.len() > 1, "{pieces:?}");
        assert!(pieces.iter().all(|piece| piece.chars().count() <= 7));
        assert_eq!(pieces.concat(), text);
    }

    #[test]
    fn identical_sentences_across_chunks_are_kept_once() {
        let first: SlicedReply = serde_json::from_str(
            r#"{"contains_chinese": true, "sentences": [
                {"text": "你好", "words": ["你", "好"]},
                {"text": "重複", "words": ["重複"]}
            ]}"#,
        )
        .expect("first reply");
        let second: SlicedReply = serde_json::from_str(
            r#"{"contains_chinese": true, "sentences": [
                {"text": "重複", "words": ["重"]},
                {"text": "再見", "words": ["再見"]}
            ]}"#,
        )
        .expect("second reply");

        let mut merge = SliceMerge::default();
        merge.add(first);
        merge.add(second);
        let SliceOutcome::Chinese(dump) = merge.finish() else {
            panic!("Chinese expected");
        };
        assert_eq!(
            dump.sentences
                .iter()
                .map(|sentence| sentence.text.as_str())
                .collect::<Vec<_>>(),
            ["你好", "重複", "再見"]
        );
        assert_eq!(dump.sentences[1].words, ["重複"]);
    }

    #[test]
    fn every_chunk_agreeing_on_no_chinese_is_not_chinese() {
        let reply: SlicedReply =
            serde_json::from_str(r#"{"contains_chinese": false, "sentences": []}"#).expect("reply");
        let mut merge = SliceMerge::default();
        merge.add(reply);
        assert!(matches!(merge.finish(), SliceOutcome::NotChinese));
    }

    #[test]
    fn contains_han_tells_a_chinese_chunk_from_an_english_one() {
        assert!(contains_han("今天天氣很好"));
        assert!(contains_han("Traditional 這個 too"));
        // The extensions are Chinese as well, not only the basic block.
        assert!(contains_han("\u{3400}"));
        assert!(!contains_han("Hello, world."));
        assert!(!contains_han("123 – punctuation!"));
    }

    #[test]
    fn english_sentences_in_a_chinese_chunk_are_not_indexed() {
        let reply: SlicedReply = serde_json::from_str(
            r#"{"contains_chinese": true, "sentences": [
                {"text": "這個學生說，他學習中國的語言。", "words": ["這個", "學生", "說", "他", "學習", "中國", "的", "語言"]},
                {"text": "This is the English narration.", "words": []}
            ]}"#,
        )
        .expect("reply");
        let mut merge = SliceMerge::default();
        merge.add(reply);
        let SliceOutcome::Chinese(dump) = merge.finish() else {
            panic!("Chinese expected");
        };
        assert_eq!(dump.sentences.len(), 1);
        assert_eq!(dump.sentences[0].text, "這個學生說，他學習中國的語言。");
    }

    #[test]
    fn an_all_english_reply_does_not_make_the_paste_chinese() {
        let reply: SlicedReply = serde_json::from_str(
            r#"{"contains_chinese": true, "sentences": [
                {"text": "This is the English narration.", "words": []}
            ]}"#,
        )
        .expect("reply");
        let mut merge = SliceMerge::default();
        merge.add(reply);
        assert!(matches!(merge.finish(), SliceOutcome::NotChinese));
    }

    #[test]
    fn a_truncated_object_loses_only_its_partial_tail() {
        let reply = concat!(
            r#"{"contains_chinese": true, "sentences": ["#,
            r#"{"text": "第一句", "words": ["第一", "句"]}, "#,
            r#"{"text": "第二句", "words": ["第二", "句"]}, "#,
            r#"{"text": "第三句", "words": ["第"#,
        );
        let recovered = repair(reply).expect("two complete sentences");
        assert!(recovered.contains_chinese);
        assert_eq!(
            recovered
                .sentences
                .iter()
                .map(|sentence| sentence.text.as_str())
                .collect::<Vec<_>>(),
            ["第一句", "第二句"]
        );
    }

    #[test]
    fn a_large_truncated_reply_keeps_every_complete_sentence() {
        let mut reply = String::from(r#"{"contains_chinese": true, "sentences": ["#);
        for n in 1..=100 {
            if n > 1 {
                reply.push_str(", ");
            }
            reply.push_str(&format!(
                r#"{{"text": "第{n}句", "words": ["第", "{n}", "句"]}}"#
            ));
        }
        reply.push_str(r#", {"text": "第一百零一句", "words": ["第一百"#);

        let recovered = repair(&reply).expect("one hundred complete sentences");
        assert_eq!(recovered.sentences.len(), 100);
        assert_eq!(recovered.sentences[99].text, "第100句");
        assert_eq!(recovered.sentences[99].words.len(), 3);
    }

    #[test]
    fn a_truncated_reply_with_no_complete_object_recovers_nothing() {
        let reply = r#"{"contains_chinese": true, "sentences": [{"text": "第一"#;
        assert!(repair(reply).is_none());
    }

    #[test]
    fn a_fenced_truncated_reply_is_repaired_too() {
        let reply = concat!(
            "```json\n",
            r#"{"contains_chinese": true, "sentences": [{"text": "好了", "words": ["好", "了"]}, {"text": "再"#,
        );
        let recovered = repair(reply).expect("one complete sentence");
        assert_eq!(recovered.sentences.len(), 1);
        assert_eq!(recovered.sentences[0].text, "好了");
    }

    #[test]
    fn resume_offset_stops_after_the_last_sentence_it_can_find() {
        let sentences: Vec<SlicedSentenceRaw> = serde_json::from_str(
            r#"[{"text": "第一句", "words": []}, {"text": "第二句", "words": []}]"#,
        )
        .expect("sentences");
        let input = "第一句\n第二句\n第三句還沒講";
        let offset = resume_offset(input, &sentences);
        assert_eq!(&input[offset..], "\n第三句還沒講");
    }

    #[test]
    fn resume_offset_keeps_the_furthest_duplicate() {
        let sentences: Vec<SlicedSentenceRaw> =
            serde_json::from_str(r#"[{"text": "好", "words": []}, {"text": "好", "words": []}]"#)
                .expect("sentences");
        let input = "好\n好\n剩下";
        let offset = resume_offset(input, &sentences);
        assert_eq!(&input[offset..], "\n剩下");
    }

    #[test]
    fn a_complete_reply_is_not_repaired() {
        let reply = r#"{"contains_chinese": true, "sentences": [{"text": "好", "words": ["好"]}]}"#;
        let parsed = parse_or_repair(reply).expect("parse").expect("reply");
        assert_eq!(parsed.sentences.len(), 1);
    }

    #[test]
    fn a_truncated_reply_is_repaired() {
        let reply = r#"{"contains_chinese": true, "sentences": [{"text": "好", "words": ["好"]}, {"text": "再"#;
        let parsed = parse_or_repair(reply).expect("repair").expect("reply");
        assert_eq!(parsed.sentences.len(), 1);
    }
}
