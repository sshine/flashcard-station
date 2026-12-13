//! Deck-ordering comparison harness for the SRS research protocol.
//!
//! The protocol is `docs/srs-comparison.md`; this file is the offline part of
//! it: it builds the sample frequency table and the personal-text fixture from
//! theirs committed sources, and it compares deck-construction orderings over a
//! synthetic learner. No database, no network, no dependencies.
//!
//! ```text
//! ordering derive   --conllu zh_gsdsimp-ud-train.conllu --top 300 \
//!                    --out research/data/frequency-sample.tsv
//! ordering text     --conllu zh_cfl-ud-test.conllu --essay CFL_F_2 \
//!                    --out research/data/personal-text.txt
//! ordering simulate --frequency research/data/frequency-sample.tsv \
//!                    --text research/data/personal-text.txt --seed 42
//! ```
//!
//! The simulator is not a model of a person. It is a stand-in whose only job is
//! to make the protocol's arithmetic visible: same learner, same review
//! capacity, same probe schedule, different orderings. It cannot show that one
//! ordering teaches better; it can show what an experiment would measure, and
//! that a fixed-interval probe on unscheduled items is not wrecked by the
//! scheduler choosing its own homework.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::process::ExitCode;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Probe days from issue #16: the same fixed intervals for every strategy.
const PROBE_DAYS: [u32; 6] = [1, 3, 7, 14, 30, 60];

/// Fewer holdout items than this and the run prints "not enough data".
const MIN_ITEMS: u32 = 30;

/// Resamples for the paired difference's percentile interval.
const BOOTSTRAP_ROUNDS: usize = 2000;

/// Initial stability of the easiest word, in days.
const S0_EASIEST_DAYS: f64 = 4.0;

/// Initial stability of the hardest word, in days.
const S0_HARDEST_DAYS: f64 = 1.8;

/// Stability an untrained word gets from nothing but known characters.
const TRANSFER_BASE_DAYS: f64 = 1.0;

/// Extra stability per unit of character familiarity.
const TRANSFER_PER_CHAR_DAYS: f64 = 2.5;

/// How much character familiarity lifts a trained word's first stability.
const TRANSFER_S0_WEIGHT: f64 = 0.15;

/// Stability multiplier after a successful review.
const REVIEW_GROWTH: f64 = 1.6;

/// Stability multiplier after a lapse.
const LAPSE_FACTOR: f64 = 0.35;

/// A lapse never takes stability below this many days.
const MIN_STABILITY_DAYS: f64 = 0.4;

/// Interval in days per day of stability: review at about 83% recall.
const INTERVAL_FACTOR: f64 = 1.9;

/// Salt for the common probe draws; held constant across strategies.
const PROBE_SALT: u64 = 0x5052_4f42_4553;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("derive") => cmd_derive(&args[1..]),
        Some("text") => cmd_text(&args[1..]),
        Some("simulate") | None => cmd_simulate(&args[1..]),
        Some("-h") | Some("--help") => {
            usage();
            Ok(())
        }
        Some(other) => Err(format!("unknown subcommand {other:?}; try --help").into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn usage() {
    println!(
        "\
ordering — the deck-ordering harness for docs/srs-comparison.md

  ordering derive --conllu <file> [--top 300] [--source <text>] --out <file>
      Count content-word lemmas in a CoNLL-U treebank into a frequency table.

  ordering text --conllu <file> --essay <id> --out <file>
      Write one essay as segmented lines: a `#` comment with the raw sentence,
      then the content words the learner would look up.

  ordering simulate [--frequency <tsv>] [--text <txt>] [--deck 80]
                    [--holdout 60] [--seed 42] [--new-per-day 5]
                    [--review-capacity 60] [--history-out <tsv>]
      Compare orderings over a synthetic learner and print the tables."
    );
}

/// `--flag value` pairs, in a map so a repeated flag keeps the last value.
struct Args {
    flags: BTreeMap<String, String>,
}

impl Args {
    fn parse(raw: &[String]) -> Result<Self> {
        let mut flags = BTreeMap::new();
        let mut rest = raw.iter();
        while let Some(flag) = rest.next() {
            let key = flag
                .strip_prefix("--")
                .ok_or_else(|| format!("expected --flag, got {flag:?}"))?;
            let value = rest
                .next()
                .ok_or_else(|| format!("--{key} needs a value"))?;
            flags.insert(key.to_string(), value.clone());
        }
        Ok(Self { flags })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.flags.get(key).map(String::as_str)
    }

    fn required(&self, key: &str) -> Result<&str> {
        self.get(key)
            .ok_or_else(|| format!("--{key} is required").into())
    }

    fn number<T: std::str::FromStr>(&self, key: &str, default: T) -> Result<T>
    where
        T::Err: std::fmt::Display,
    {
        match self.get(key) {
            Some(text) => text
                .parse()
                .map_err(|error| format!("--{key}: {error}").into()),
            None => Ok(default),
        }
    }
}

// --- CoNLL-U -----------------------------------------------------------------

struct Token {
    form: String,
    lemma: String,
    upos: String,
    translit: Option<String>,
}

struct Sentence {
    id: String,
    text: String,
    tokens: Vec<Token>,
}

fn read_conllu(path: &str) -> Result<Vec<Sentence>> {
    let data = fs::read_to_string(path)?;
    let mut sentences = Vec::new();
    let mut id = String::new();
    let mut text = String::new();
    let mut tokens = Vec::new();

    for line in data.lines() {
        if let Some(rest) = line.strip_prefix("# sent_id = ") {
            id = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("# text = ") {
            text = rest.trim().to_string();
        } else if line.trim().is_empty() {
            if !tokens.is_empty() {
                sentences.push(Sentence {
                    id: std::mem::take(&mut id),
                    text: std::mem::take(&mut text),
                    tokens: std::mem::take(&mut tokens),
                });
            }
        } else if !line.starts_with('#') {
            let columns: Vec<&str> = line.split('\t').collect();
            // A plain token row: multiword-token ranges ("1-2") are skipped.
            if columns.len() >= 10 && columns[0].chars().all(|c| c.is_ascii_digit()) {
                let translit = columns[9].split('|').find_map(|feature| {
                    feature
                        .strip_prefix("Translit=")
                        .map(|value| value.to_string())
                });
                tokens.push(Token {
                    form: columns[1].to_string(),
                    lemma: columns[2].to_string(),
                    upos: columns[3].to_string(),
                    translit,
                });
            }
        }
    }

    if !tokens.is_empty() {
        sentences.push(Sentence { id, text, tokens });
    }
    Ok(sentences)
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

/// The word as a lookup target: Han characters only, one to four of them.
fn lookup_word(text: &str) -> Option<&str> {
    let len = text.chars().count();
    if (1..=4).contains(&len) && text.chars().all(is_han) {
        Some(text)
    } else {
        None
    }
}

fn is_content_tag(upos: &str) -> bool {
    matches!(upos, "NOUN" | "VERB" | "ADJ" | "ADV")
}

// --- derive: frequency table ------------------------------------------------

fn cmd_derive(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw)?;
    let sentences = read_conllu(args.required("conllu")?)?;
    let top: usize = args.number("top", 300)?;
    let source = args
        .get("source")
        .unwrap_or("Universal Dependencies UD_Chinese-GSDSimp, train split")
        .to_string();
    let out = args.required("out")?.to_string();

    #[derive(Default)]
    struct Tally {
        count: u64,
        tags: BTreeMap<String, u64>,
        translits: BTreeMap<String, u64>,
    }

    let mut tallies: BTreeMap<String, Tally> = BTreeMap::new();
    for sentence in &sentences {
        for token in &sentence.tokens {
            if token.upos == "PROPN" || !is_content_tag(&token.upos) {
                continue;
            }
            let Some(word) = lookup_word(&token.lemma) else {
                continue;
            };
            let tally = tallies.entry(word.to_string()).or_default();
            tally.count += 1;
            *tally.tags.entry(token.upos.clone()).or_insert(0) += 1;
            if let Some(translit) = &token.translit {
                *tally.translits.entry(translit.clone()).or_insert(0) += 1;
            }
        }
    }

    let mut rows: Vec<(&String, &Tally)> = tallies.iter().collect();
    rows.sort_by(|(word_a, a), (word_b, b)| b.count.cmp(&a.count).then(word_a.cmp(word_b)));

    let mut output = String::new();
    output.push_str("# Sample Chinese word-frequency table (research fixture).\n");
    output.push_str(&format!("# source: {source}\n"));
    output.push_str("# licence: CC BY-SA 4.0 — https://creativecommons.org/licenses/by-sa/4.0/\n");
    output.push_str(
        "# counts: lemma occurrences tagged NOUN/VERB/ADJ/ADV, Han-only, 1-4 characters\n",
    );
    output
        .push_str("# see research/data/PROVENANCE.md for checksums and the reproducing command\n");
    output.push_str("rank\tword\tpinyin\tcount\tupos\n");
    for (rank, (word, tally)) in rows.iter().take(top).enumerate() {
        let upos = tally
            .tags
            .iter()
            .max_by(|(tag_a, a), (tag_b, b)| a.cmp(b).then(tag_b.cmp(tag_a)))
            .map(|(tag, _)| tag.as_str())
            .unwrap_or("NOUN");
        let pinyin = tally
            .translits
            .iter()
            .max_by(|(text_a, a), (text_b, b)| a.cmp(b).then(text_b.cmp(text_a)))
            .map(|(text, _)| text.as_str())
            .unwrap_or("");
        output.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            rank + 1,
            word,
            pinyin,
            tally.count,
            upos
        ));
    }

    fs::write(&out, output)?;
    println!(
        "wrote {out}: {} words, {} distinct content words in the source",
        rows.len().min(top),
        rows.len()
    );
    Ok(())
}

// --- text: one essay as a segmented fixture ---------------------------------

fn cmd_text(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw)?;
    let sentences = read_conllu(args.required("conllu")?)?;
    let essay = args.required("essay")?.to_string();
    let out = args.required("out")?.to_string();

    let mut selected: Vec<(u32, &Sentence)> = sentences
        .iter()
        .filter_map(|sentence| {
            let rest = sentence.id.strip_prefix(&format!("{essay}-"))?;
            let number: u32 = rest.split('_').next()?.parse().ok()?;
            Some((number, sentence))
        })
        .collect();
    selected.sort_by_key(|(number, _)| *number);
    if selected.is_empty() {
        return Err(format!("no sentences for essay {essay:?}").into());
    }

    let mut output = String::new();
    let mut written = 0usize;
    for (_, sentence) in &selected {
        output.push_str(&format!("# {} {}\n", sentence.id, sentence.text));
        let words: Vec<&str> = sentence
            .tokens
            .iter()
            .filter(|token| is_content_tag(&token.upos))
            .filter_map(|token| lookup_word(&token.form))
            .collect();
        written += words.len();
        output.push_str(&words.join(" "));
        output.push('\n');
        output.push('\n');
    }

    fs::write(&out, output)?;
    println!(
        "wrote {out}: {} sentences, {written} content-word tokens",
        selected.len()
    );
    Ok(())
}

// --- frequency table and personal text --------------------------------------

struct TableEntry {
    word: String,
    count: u64,
}

fn read_frequency(path: &str) -> Result<Vec<TableEntry>> {
    let data = fs::read_to_string(path)?;
    let mut entries = Vec::new();
    for line in data.lines() {
        if line.starts_with('#') || line.trim().is_empty() || line.starts_with("rank\t") {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        if columns.len() < 4 {
            return Err(format!("{path}: expected rank/word/pinyin/count, got {line:?}").into());
        }
        entries.push(TableEntry {
            word: columns[1].to_string(),
            count: columns[3].parse()?,
        });
    }
    if entries.is_empty() {
        return Err(format!("{path}: no rows").into());
    }
    Ok(entries)
}

fn read_text(path: &str) -> Result<Vec<String>> {
    let data = fs::read_to_string(path)?;
    let mut tokens = Vec::new();
    for line in data.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        tokens.extend(line.split_whitespace().map(|token| token.to_string()));
    }
    if tokens.is_empty() {
        return Err(format!("{path}: no tokens").into());
    }
    Ok(tokens)
}

// --- the simulated learner ---------------------------------------------------

struct Word {
    text: String,
    rank: usize,
    chars: Vec<char>,
}

impl Word {
    fn chars_of(text: &str) -> Vec<char> {
        let mut chars: Vec<char> = text.chars().collect();
        chars.sort_unstable();
        chars.dedup();
        chars
    }
}

struct Config {
    deck: usize,
    holdout: usize,
    seed: u64,
    new_per_day: usize,
    review_capacity: usize,
    history_out: Option<String>,
}

struct Memory {
    stability: f64,
    last_day: u32,
    due_day: u32,
}

struct Review {
    strategy: &'static str,
    day: u32,
    word: String,
    elapsed: u32,
    before: f64,
    probability: f64,
    recalled: bool,
}

struct Outcome {
    name: &'static str,
    deck: usize,
    last_intro_day: u32,
    coverage: f64,
    reviews: usize,
    history: Vec<Review>,
    holdout: Vec<(u32, bool)>,
    target: Vec<(u32, bool)>,
}

/// The power-law forgetting curve FSRS uses: `S` days of stability is 90%
/// recall, and recall falls off hyperbolically rather than exponentially.
fn recall_probability(stability: f64, elapsed: f64) -> f64 {
    if stability <= 0.0 {
        return 0.0;
    }
    (1.0 + elapsed / (9.0 * stability)).recip().clamp(0.0, 1.0)
}

/// First stability falls with frequency rank: rarer words are harder.
fn base_stability(rank: usize, max_rank: usize) -> f64 {
    let difficulty = ((rank + 1) as f64).ln() / ((max_rank + 2) as f64).ln();
    S0_EASIEST_DAYS - (S0_EASIEST_DAYS - S0_HARDEST_DAYS) * difficulty
}

/// How familiar a word's characters are from words already introduced.
///
/// This is the one channel by which unscheduled words can improve: characters
/// met in trained words. It is also the mechanism the component-ordering
/// hypothesis (#14) claims to exploit, so the harness models it explicitly
/// rather than letting the holdout move for unexplained reasons.
fn familiarity(chars: &[char], char_words: &BTreeMap<char, u32>) -> f64 {
    if chars.is_empty() {
        return 0.0;
    }
    let total: f64 = chars
        .iter()
        .map(|c| {
            let seen = char_words.get(c).copied().unwrap_or(0) as f64;
            (1.0 + seen).ln().min(3.0)
        })
        .sum();
    total / chars.len() as f64
}

/// Stability of a word nobody scheduled: transfer from known characters only.
fn untrained_stability(chars: &[char], char_words: &BTreeMap<char, u32>) -> f64 {
    TRANSFER_BASE_DAYS + TRANSFER_PER_CHAR_DAYS * familiarity(chars, char_words)
}

/// Days until the next review, with a deterministic per-word fuzz.
fn interval_days(stability: f64, seed: u64, word: usize) -> u32 {
    let fuzz = 0.9 + 0.2 * hash01(seed, 0x1d7e, word as u64, 0);
    (stability * INTERVAL_FACTOR * fuzz).max(1.0).round() as u32
}

fn simulate(
    name: &'static str,
    deck: &[usize],
    words: &[Word],
    holdout: &[usize],
    target: &[usize],
    target_tokens: &[usize],
    config: &Config,
) -> Outcome {
    let max_rank = words.len().saturating_sub(1);
    let days = *PROBE_DAYS.last().expect("probe days are fixed");
    let salt = fnv1a(name);
    let mut memory: BTreeMap<usize, Memory> = BTreeMap::new();
    let mut char_words: BTreeMap<char, u32> = BTreeMap::new();
    let mut history = Vec::new();
    let mut holdout_rows = Vec::new();
    let mut target_rows = Vec::new();
    let mut next_new = 0usize;
    let mut last_intro_day = 0u32;

    for day in 0..=days {
        // Probes come first, before the day's reviews: a card reviewed today
        // must not look better at a probe just because it was reviewed today.
        if PROBE_DAYS.contains(&day) {
            for &word in holdout {
                let stability = untrained_stability(&words[word].chars, &char_words);
                let probability = recall_probability(stability, day as f64);
                let draw = hash01(config.seed, PROBE_SALT, word as u64, day as u64);
                holdout_rows.push((day, draw < probability));
            }
            for &word in target {
                let (stability, elapsed) = match memory.get(&word) {
                    Some(memory) => (memory.stability, day.saturating_sub(memory.last_day)),
                    None => (untrained_stability(&words[word].chars, &char_words), day),
                };
                let probability = recall_probability(stability, elapsed as f64);
                let draw = hash01(config.seed, PROBE_SALT, word as u64, day as u64);
                target_rows.push((day, draw < probability));
            }
        }

        let mut budget = config.review_capacity;

        // Due reviews, oldest due first: the deck cannot exceed capacity.
        let mut due: Vec<(u32, usize)> = memory
            .iter()
            .filter(|(_, memory)| memory.due_day <= day)
            .map(|(&word, memory)| (memory.due_day, word))
            .collect();
        due.sort_unstable();
        for (_, word) in due.into_iter().take(budget) {
            let memory = memory.get_mut(&word).expect("due cards are in memory");
            let elapsed = day.saturating_sub(memory.last_day);
            let probability = recall_probability(memory.stability, elapsed as f64);
            let draw = hash01(config.seed, salt, word as u64, day as u64);
            let recalled = draw < probability;
            let before = memory.stability;
            memory.stability = if recalled {
                memory.stability * REVIEW_GROWTH
            } else {
                (memory.stability * LAPSE_FACTOR).max(MIN_STABILITY_DAYS)
            };
            memory.last_day = day;
            memory.due_day = day + interval_days(memory.stability, config.seed, word);
            history.push(Review {
                strategy: name,
                day,
                word: words[word].text.clone(),
                elapsed,
                before,
                probability,
                recalled,
            });
            budget -= 1;
        }

        // New cards, in the strategy's order, sharing the day's capacity.
        let mut introduced_today = 0;
        while budget > 0 && next_new < deck.len() && introduced_today < config.new_per_day {
            let word = deck[next_new];
            next_new += 1;
            introduced_today += 1;
            budget -= 1;
            last_intro_day = day;
            let familiarity = familiarity(&words[word].chars, &char_words);
            let stability = base_stability(words[word].rank, max_rank)
                * (1.0 + TRANSFER_S0_WEIGHT * familiarity);
            memory.insert(
                word,
                Memory {
                    stability,
                    last_day: day,
                    due_day: day + interval_days(stability, config.seed, word),
                },
            );
            for &c in &words[word].chars {
                *char_words.entry(c).or_insert(0) += 1;
            }
            history.push(Review {
                strategy: name,
                day,
                word: words[word].text.clone(),
                elapsed: 0,
                before: stability,
                probability: 1.0,
                recalled: true,
            });
        }
    }

    let decked: std::collections::BTreeSet<usize> = deck.iter().copied().collect();
    let covered = target_tokens
        .iter()
        .filter(|token| decked.contains(token))
        .count();
    let coverage = if target_tokens.is_empty() {
        0.0
    } else {
        covered as f64 / target_tokens.len() as f64
    };

    Outcome {
        name,
        deck: deck.len(),
        last_intro_day,
        coverage,
        reviews: history.len(),
        history,
        holdout: holdout_rows,
        target: target_rows,
    }
}

// --- deck strategies ---------------------------------------------------------

/// Rank order, the baseline every other ordering must beat.
fn deck_frequency(pool: &[usize], size: usize) -> Vec<usize> {
    pool.iter().copied().take(size).collect()
}

/// Rarest first: a deliberate negative control. If the harness cannot tell
/// this apart from rank order, it cannot tell anything apart.
fn deck_rare(pool: &[usize], size: usize) -> Vec<usize> {
    pool.iter().rev().copied().take(size).collect()
}

/// The words of the personal text first, by how often that text uses them,
/// then the rest of the frequency table to fill the deck. Text-only words are
/// eligible: the whole point of this mode is the vocabulary the text needs.
fn deck_personal(
    pool: &[usize],
    size: usize,
    text_counts: &BTreeMap<usize, u32>,
    first_seen: &BTreeMap<usize, usize>,
) -> Vec<usize> {
    let mut ranked: Vec<(usize, u32, usize)> = text_counts
        .iter()
        .map(|(&word, &count)| (word, count, *first_seen.get(&word).unwrap_or(&0)))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    let mut deck = Vec::with_capacity(size);
    for (word, _, _) in ranked {
        if deck.len() == size {
            break;
        }
        deck.push(word);
    }
    for &word in pool {
        if deck.len() == size {
            break;
        }
        if !deck.contains(&word) {
            deck.push(word);
        }
    }
    deck
}

/// Component-clustered order: after the most frequent word, each next card is
/// the one sharing the most characters with the cards already in the deck.
fn deck_component(pool: &[usize], size: usize, words: &[Word]) -> Vec<usize> {
    let mut deck = Vec::with_capacity(size);
    let Some(&first) = pool.first() else {
        return deck;
    };
    deck.push(first);
    let mut known: std::collections::BTreeSet<char> = words[first].chars.iter().copied().collect();
    while deck.len() < size {
        let mut best: Option<(usize, usize)> = None;
        for &candidate in pool {
            if deck.contains(&candidate) {
                continue;
            }
            let shared = words[candidate]
                .chars
                .iter()
                .filter(|c| known.contains(c))
                .count();
            // Ties keep the earlier (more frequent) candidate: `>` not `>=`.
            if best.is_none_or(|(shared_best, _)| shared > shared_best) {
                best = Some((shared, candidate));
            }
        }
        match best {
            Some((_, candidate)) => {
                deck.push(candidate);
                known.extend(words[candidate].chars.iter().copied());
            }
            None => break,
        }
    }
    deck
}

// --- statistics --------------------------------------------------------------

/// Wilson score interval for a single proportion, at 95%.
fn wilson(successes: u32, items: u32) -> (f64, f64) {
    if items == 0 {
        return (0.0, 1.0);
    }
    let n = items as f64;
    let p = successes as f64 / n;
    let z = 1.96;
    let denominator = 1.0 + z * z / n;
    let centre = p + z * z / (2.0 * n);
    let spread = z * ((p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt());
    (
        ((centre - spread) / denominator).clamp(0.0, 1.0),
        ((centre + spread) / denominator).clamp(0.0, 1.0),
    )
}

struct Difference {
    items: usize,
    baseline: f64,
    other: f64,
    difference: f64,
    low: f64,
    high: f64,
}

/// Paired difference in recall rates with a seeded percentile bootstrap.
///
/// Items are the unit: the same holdout word is probed at the same day under
/// both strategies, and the probe draw is shared, so pairing removes the
/// between-item variance that dominates an unpaired comparison.
fn paired_difference(pairs: &[(bool, bool)], seed: u64, day: u32, salt: u64) -> Difference {
    let items = pairs.len();
    if items == 0 {
        return Difference {
            items: 0,
            baseline: 0.0,
            other: 0.0,
            difference: 0.0,
            low: 0.0,
            high: 0.0,
        };
    }
    let baseline_hits = pairs.iter().filter(|(baseline, _)| *baseline).count();
    let other_hits = pairs.iter().filter(|(_, other)| *other).count();
    let mut rng = Rng::new(fnv1a(&format!("{seed}:{day}:{salt}")));
    let mut diffs = Vec::with_capacity(BOOTSTRAP_ROUNDS);
    for _ in 0..BOOTSTRAP_ROUNDS {
        let mut baseline_sum = 0i64;
        let mut other_sum = 0i64;
        for _ in 0..items {
            let index = (rng.next_u64() % items as u64) as usize;
            let (baseline, other) = pairs[index];
            baseline_sum += baseline as i64;
            other_sum += other as i64;
        }
        diffs.push((other_sum - baseline_sum) as f64 / items as f64);
    }
    diffs.sort_by(f64::total_cmp);
    Difference {
        items,
        baseline: baseline_hits as f64 / items as f64,
        other: other_hits as f64 / items as f64,
        difference: (other_hits as f64 - baseline_hits as f64) / items as f64,
        low: diffs[(0.025 * BOOTSTRAP_ROUNDS as f64) as usize],
        high: diffs[(0.975 * BOOTSTRAP_ROUNDS as f64) as usize],
    }
}

// --- deterministic randomness ------------------------------------------------

/// splitmix64: one integer of state, no crate, the same numbers everywhere.
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.state)
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            let other = (self.next_u64() % (index as u64 + 1)) as usize;
            items.swap(index, other);
        }
    }
}

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn hash01(seed: u64, a: u64, b: u64, c: u64) -> f64 {
    let mixed = mix(seed ^ mix(a ^ mix(b ^ mix(c))));
    (mixed >> 11) as f64 / (1u64 << 53) as f64
}

fn fnv1a(text: &str) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325;
    for byte in text.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

// --- simulate: compare the orderings ----------------------------------------

fn cmd_simulate(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw)?;
    let frequency_path = args
        .get("frequency")
        .unwrap_or("research/data/frequency-sample.tsv");
    let text_path = args
        .get("text")
        .unwrap_or("research/data/personal-text.txt");
    let config = Config {
        deck: args.number("deck", 80)?,
        holdout: args.number("holdout", 60)?,
        seed: args.number("seed", 42)?,
        new_per_day: args.number("new-per-day", 5)?,
        review_capacity: args.number("review-capacity", 60)?,
        history_out: args.get("history-out").map(|path| path.to_string()),
    };

    let table = read_frequency(frequency_path)?;
    let table_total: u64 = table.iter().map(|entry| entry.count).sum();
    let text = read_text(text_path)?;

    // One universe for every strategy: the table's words in rank order, then
    // the text's vocabulary that the table lacks, in order of first use.
    let mut words: Vec<Word> = Vec::new();
    let mut index_of: BTreeMap<String, usize> = BTreeMap::new();
    for entry in &table {
        if index_of.contains_key(&entry.word) {
            continue;
        }
        index_of.insert(entry.word.clone(), words.len());
        words.push(Word {
            chars: Word::chars_of(&entry.word),
            text: entry.word.clone(),
            rank: words.len(),
        });
    }
    let table_len = words.len();
    let mut text_counts: BTreeMap<usize, u32> = BTreeMap::new();
    let mut first_seen: BTreeMap<usize, usize> = BTreeMap::new();
    let mut target_tokens = Vec::with_capacity(text.len());
    for (position, token) in text.iter().enumerate() {
        let index = match index_of.get(token) {
            Some(&index) => index,
            None => {
                let rank = words.len();
                index_of.insert(token.clone(), rank);
                words.push(Word {
                    chars: Word::chars_of(token),
                    text: token.clone(),
                    rank,
                });
                rank
            }
        };
        *text_counts.entry(index).or_insert(0) += 1;
        first_seen.entry(index).or_insert(position);
        target_tokens.push(index);
    }
    let mut target: Vec<usize> = text_counts.keys().copied().collect();
    target.sort_unstable();

    if config.deck == 0 {
        return Err("--deck must be at least 1".into());
    }

    // The holdout: stratified by frequency band, identical for every strategy,
    // and removed from every deck's candidate pool.
    let holdout = stratified_holdout(table_len, config.holdout, config.seed)?;
    let in_holdout: std::collections::BTreeSet<usize> = holdout.iter().copied().collect();
    let pool: Vec<usize> = (0..table_len)
        .filter(|word| !in_holdout.contains(word))
        .collect();
    if config.deck > pool.len() {
        return Err(format!(
            "--deck {} exceeds the {} candidates left after a holdout of {}",
            config.deck,
            pool.len(),
            holdout.len()
        )
        .into());
    }

    let decks: Vec<(&'static str, Vec<usize>)> = vec![
        ("frequency", deck_frequency(&pool, config.deck)),
        (
            "personal",
            deck_personal(&pool, config.deck, &text_counts, &first_seen),
        ),
        ("component", deck_component(&pool, config.deck, &words)),
        ("rare", deck_rare(&pool, config.deck)),
    ];

    let mut outcomes = Vec::new();
    for (name, deck) in &decks {
        outcomes.push(simulate(
            name,
            deck,
            &words,
            &holdout,
            &target,
            &target_tokens,
            &config,
        ));
    }
    if let Some(path) = &config.history_out {
        fs::write(path, "")?;
        for outcome in &outcomes {
            append_history(path, outcome)?;
        }
    }

    report(
        &outcomes,
        &words,
        &holdout,
        table_len,
        table_total,
        text.len(),
        &config,
    );
    Ok(())
}

fn stratified_holdout(table_len: usize, size: usize, seed: u64) -> Result<Vec<usize>> {
    if size > table_len {
        return Err(format!("--holdout {size} exceeds the {table_len}-word table").into());
    }
    let bands = 4.min(size);
    let mut rng = Rng::new(fnv1a(&format!("holdout:{seed}")));
    let mut holdout = Vec::with_capacity(size);
    for band in 0..bands {
        let start = band * table_len / bands;
        let end = (band + 1) * table_len / bands;
        let mut indices: Vec<usize> = (start..end).collect();
        rng.shuffle(&mut indices);
        let quota = size / bands + usize::from(band < size % bands);
        holdout.extend(indices.into_iter().take(quota));
    }
    holdout.sort_unstable();
    Ok(holdout)
}

fn append_history(path: &str, outcome: &Outcome) -> Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for review in &outcome.history {
        writeln!(
            file,
            "{}\t{}\t{}\t{}\t{:.2}\t{:.3}\t{}",
            review.strategy,
            review.day,
            review.word,
            review.elapsed,
            review.before,
            review.probability,
            if review.recalled { 1 } else { 0 }
        )?;
    }
    Ok(())
}

// --- the report --------------------------------------------------------------

fn report(
    outcomes: &[Outcome],
    words: &[Word],
    holdout: &[usize],
    table_len: usize,
    table_total: u64,
    text_tokens: usize,
    config: &Config,
) {
    println!("flashcard-station deck-ordering harness — synthetic learner, offline");
    println!(
        "seed {}; days {}; deck {}; holdout {}/{}; new cards/day {}; review capacity {}/day",
        config.seed,
        PROBE_DAYS.last().copied().unwrap_or(60),
        config.deck,
        holdout.len(),
        table_len,
        config.new_per_day,
        config.review_capacity
    );
    println!(
        "frequency table: {table_len} words over {table_total} occurrences; personal text: \
         {text_tokens} content-word tokens; {} words in the universe",
        words.len()
    );
    println!(
        "learner: FSRS-shaped forgetting R(t)=(1+t/9S)^-1, S0 {S0_EASIEST_DAYS}–{S0_HARDEST_DAYS} d by rank,"
    );
    println!("         x{REVIEW_GROWTH} growth, x{LAPSE_FACTOR} lapse, character-transfer bonus");
    println!();
    println!("NOTE: the learner is simulated. These numbers validate the harness, not the");
    println!("      hypothesis. Only the holdout is unconfounded; a rate on scheduled cards");
    println!("      is not evidence, because the deck chose what to schedule.");
    println!();

    println!("== Decks");
    println!(
        "{:<13} {:>5} {:>9} {:>7} {:>9}",
        "strategy", "deck", "last new", "reviews", "coverage"
    );
    for outcome in outcomes {
        println!(
            "{:<13} {:>5} {:>9} {:>7} {:>8.1}%",
            outcome.name,
            outcome.deck,
            format!("d{}", outcome.last_intro_day),
            outcome.reviews,
            outcome.coverage * 100.0
        );
    }
    println!("coverage: share of the personal text's content-word tokens in the deck.");
    println!();

    let enough = holdout.len() as u32 >= MIN_ITEMS;
    println!(
        "== Holdout recall by probe day ({} items, never scheduled)",
        holdout.len()
    );
    println!(
        "{:<13} {:>4} {:>6} {:>7} {:>8}  {}",
        "strategy", "day", "n", "recall", "rate", "95% CI (Wilson)"
    );
    for outcome in outcomes {
        for &day in &PROBE_DAYS {
            let (hits, items) = tally(&outcome.holdout, day);
            let (low, high) = wilson(hits, items);
            println!(
                "{:<13} {:>4} {:>6} {:>7} {:>7.1}%  {:.1}–{:.1}%",
                outcome.name,
                day,
                items,
                hits,
                percent(hits, items),
                low * 100.0,
                high * 100.0
            );
        }
    }
    if !enough {
        println!(
            "holdout n={} < {MIN_ITEMS}: NOT ENOUGH DATA; treat every row above as an anecdote.",
            holdout.len()
        );
    }
    println!();

    println!("== Personal-text vocabulary recall by probe day");
    println!(
        "{:<13} {:>4} {:>6} {:>7} {:>8}  {}",
        "strategy", "day", "n", "recall", "rate", "95% CI (Wilson)"
    );
    for outcome in outcomes {
        for &day in &PROBE_DAYS {
            let (hits, items) = tally(&outcome.target, day);
            let (low, high) = wilson(hits, items);
            println!(
                "{:<13} {:>4} {:>6} {:>7} {:>7.1}%  {:.1}–{:.1}%",
                outcome.name,
                day,
                items,
                hits,
                percent(hits, items),
                low * 100.0,
                high * 100.0
            );
        }
    }
    println!();

    let baseline = outcomes
        .iter()
        .position(|outcome| outcome.name == "frequency")
        .unwrap_or(0);
    println!(
        "== Paired difference vs {} (percentage points; bootstrap 95% CI, {} resamples)",
        outcomes[baseline].name, BOOTSTRAP_ROUNDS
    );
    println!(
        "{:<13} {:<8} {:>4} {:>6} {:>9} {:>9} {:>16}",
        "strategy", "measure", "day", "items", "baseline", "strategy", "difference [CI]"
    );
    for (position, outcome) in outcomes.iter().enumerate() {
        if position == baseline {
            continue;
        }
        for (measure, key) in [("holdout", 0u64), ("text", 1u64)] {
            for &day in &PROBE_DAYS {
                let pairs = paired(&outcomes[baseline], outcome, measure == "holdout", day);
                let difference = paired_difference(&pairs, config.seed, day, key);
                let marker = if difference.low > 0.0 {
                    " +"
                } else if difference.high < 0.0 {
                    " -"
                } else {
                    " ="
                };
                println!(
                    "{:<13} {:<8} {:>4} {:>6} {:>8.1}% {:>8.1}%  {:>+6.1} [{:>+6.1}, {:>+6.1}] {}",
                    outcome.name,
                    measure,
                    day,
                    difference.items,
                    difference.baseline * 100.0,
                    difference.other * 100.0,
                    difference.difference * 100.0,
                    difference.low * 100.0,
                    difference.high * 100.0,
                    marker
                );
            }
        }
    }
    println!("markers: '+' CI wholly above 0, '-' wholly below 0, '=' interval spans 0.");
    println!("association under one synthetic learner, not proof; n and CI travel with every");
    println!("number, and a fixed-interval probe is the only measure the deck cannot choose.");
}

/// Count recall at one probe day: (hits, items).
fn tally(rows: &[(u32, bool)], day: u32) -> (u32, u32) {
    let items: Vec<&(u32, bool)> = rows.iter().filter(|(probe, _)| *probe == day).collect();
    let hits = items.iter().filter(|(_, recalled)| *recalled).count();
    (hits as u32, items.len() as u32)
}

fn percent(hits: u32, items: u32) -> f64 {
    if items == 0 {
        0.0
    } else {
        hits as f64 / items as f64 * 100.0
    }
}

/// Match probe outcomes word by word at one day, for the paired difference.
fn paired(baseline: &Outcome, other: &Outcome, holdout: bool, day: u32) -> Vec<(bool, bool)> {
    let (left, right) = if holdout {
        (&baseline.holdout, &other.holdout)
    } else {
        (&baseline.target, &other.target)
    };
    let left: Vec<bool> = left
        .iter()
        .filter(|(probe, _)| *probe == day)
        .map(|(_, recalled)| *recalled)
        .collect();
    let right: Vec<bool> = right
        .iter()
        .filter(|(probe, _)| *probe == day)
        .map(|(_, recalled)| *recalled)
        .collect();
    left.into_iter().zip(right).collect()
}
