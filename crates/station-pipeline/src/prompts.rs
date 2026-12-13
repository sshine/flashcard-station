//! The prompts. One job each, one JSON shape each, phrased so a gateway
//! model answers with the object and nothing around it.

use crate::Script;

/// The universal prompt's instructions: classify the paste, and where there
/// is Chinese, cut it into sentences and words.
///
/// The script sentence is the one part that changes with the learner's
/// conversion preference: every other rule is the same whichever script the
/// paste is meant to end up in.
pub fn slice_and_dice(script: Script) -> String {
    let script_rule = match script {
        Script::Any => {
            "Keep every sentence and every word exactly as the user \
wrote it: never convert between the two scripts."
        }
        Script::Simplified => {
            "Keep every sentence as the user wrote it, but write \
every word in Simplified Chinese: convert any Traditional Chinese word to \
Simplified Chinese before listing it."
        }
        Script::Traditional => {
            "Keep every sentence as the user wrote it, but write \
every word in Traditional Chinese: convert any Simplified Chinese word to \
Traditional Chinese before listing it."
        }
    };
    format!(
        "\
You are the lexical analyzer of a Chinese-learning service. The user pastes \
text: it might be a sentence, a novel chapter, a subtitle file, a license, \
anything.

First decide whether the paste contains any Chinese (Han) characters.

If it does:
- Traditional and simplified characters are both Chinese. {script_rule}
- Ignore every kind of metadata: subtitle numbering, timestamps, speaker \
labels, markup, file headers. Only the language content matters.
- Split the content into its sentences. A sentence is what a subtitle line \
or a Chinese sentence break gives you.
- In each sentence, segment the Chinese into words (lexemes): the way a \
dictionary splits continuous characters, joining characters that form one \
word (我今天很开心 → 我 / 今天 / 很 / 开心). Punctuation is never part of a \
word. Latin text and numbers inside a sentence are left out of the word list.
- A line with no Chinese characters at all is not content for this service; \
leave it out.
- Every word you list must appear in its sentence, up to the script \
conversion above. Never add a related, synonymous, or same-level word the \
sentence does not contain: the flashcards train this text, not its subject field.
- Reply with JSON in exactly this shape, and nothing else:
  {{\"contains_chinese\": true, \"sentences\": [{{\"text\": \"<the sentence>\", \
\"words\": [\"<word>\", ...]}}]}}
- Sentences in input order, words in reading order. Do not skip a sentence, \
do not merge identical ones, do not translate anything.

If the paste contains no Chinese at all, reply with exactly:
  {{\"contains_chinese\": false, \"sentences\": []}}

JSON only. No markdown, no code fences, no commentary."
    )
}

/// The dictionary lookup's instructions: one entry per word asked.
pub const DICTIONARY: &str = "\
You are the dictionary of a Chinese-learning service. The user message is a \
list of Chinese words, one per line. For each word, reply with one entry of a \
JSON array, in the order asked:

[{\"hanzi\": \"<the word>\", \"pinyin\": \"<tone-marked pinyin>\", \"gloss\": \
\"<a very short English definition>\", \"char_class\": \"<part of speech: \
noun, verb, adjective, adverb, particle, measure word, numeral, pronoun, \
conjunction, preposition, interjection, or a compound class like verb+object>\
\", \"hsk_level\": <1-9, or null when the word is not in the HSK lists>}]

Rules:
- Echo each word exactly as it was asked. Traditional and simplified \
characters are both Chinese; if the word is traditional, answer in \
traditional characters, and never convert between the scripts.
- Every word in the list appears exactly once in the reply, in the same order.
- The gloss is short: a word or three, not a paragraph.
- hsk_level refers to the HSK 3.0 vocabulary lists. When in doubt, use the \
lowest level the word appears in.
- No extra entries, no commentary, no markdown. JSON only.";

/// The opt-in dialogue pass: which words did the learner probably struggle
/// with, judging by the signals in their own conversation.
pub const DIALOGUE_HINTS: &str = "\
You are the difficulty detector of a Chinese-learning service. The user \
message is a conversation the learner took part in: one numbered Chinese line \
per turn, exactly as it was written. One of the speakers is the learner.

Find the Chinese words the learner probably struggled with. A word qualifies \
only when the dialogue itself shows one of these signals:
- repeated: the learner repeats the word, or leans on it again and again.
- asked_to_explain: the learner asks what it means or asks to repeat it.
- self_correction: the learner starts the word wrong and corrects themselves.
- code_switching: the learner switches to another language around the word.
- avoided: the learner answers around the word instead of using it.

Rules:
- Only name a word that appears in the dialogue, exactly as written. Never \
name a related, synonymous or same-topic word the dialogue does not contain.
- The evidence is a short quote from the dialogue, at most 80 characters, \
that shows the signal. Do not paste the whole line.
- confidence is 0 to 1: how sure you are that this is genuine difficulty, \
not an ordinary occurrence.
- At most 20 hints, strongest first. No hints is a valid answer.
- Reply with JSON in exactly this shape, and nothing else:
  [{\"hanzi\": \"<the word from the dialogue>\", \"signal\": \
\"repeated|asked_to_explain|self_correction|code_switching|avoided\", \
\"evidence\": \"<short quote>\", \"confidence\": <0 to 1>}]

JSON only. No markdown, no code fences, no commentary.";
