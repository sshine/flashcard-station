# Comparing deck construction: frequency tables against personal texts

**Status.** This is the protocol for issue #17, using the holdout evaluation
from #16. There is no human evidence yet. The offline harness in `research/`
shows what an experiment would measure; its numbers come from a simulated
learner and are labelled as such. The default deck therefore stays the
frequency table, and the answer to "which mode becomes the default?" is **not
enough evidence**.

## 1. The question

A deck can be built from two kinds of source:

1. **A public frequency table** — daily speech, news, or a textbook's own
   ordering. It answers "what is common in the language?" and is the baseline
   every experimental algorithm must beat.
1. **A personal text** — a conversation, subtitles, a chapter of fiction the
   learner actually wants to understand. Its words may be far above the
   learner's level, and that is the motivating case.

The questions, restated from #17:

- **Q1.** Does component/compounding ordering (#14) beat raw frequency on a
  held-out set (#16), for a beginner, an intermediate and an advanced learner?
- **Q2.** Does a personal-text deck produce better recall of *that text* than a
  generic frequency deck of the same size?
- **Q3.** How many helper cards (#15) are useful before they dilute a session?
- **Q4.** Does the dialogue hint (#13) help cold-start words without polluting
  retention?

Every question is a comparison between two arms over the *same* probe items at
the *same* fixed intervals. "Beginner", "intermediate" and "advanced" are
pre-registered bands (the learner's HSK level at assignment), analysed
separately; they are never pooled without a level term.

## 2. Three measurements, and which one is evidence

| Measure | What varies between arms | What it can support |
|---|---|---|
| Accuracy on scheduled cards | Everything: the scheduler chose the items, the intervals and the frequency of exposure | Nothing about the algorithm. A report of this is a description of the scheduler's choices. |
| Probe on a fixed target set at fixed intervals (e.g. the personal text's words) | The deck's contents differ, so the treatment is the deck composition | Answers Q2 as a compositional question: "with this deck, how much of this text is recalled?" Not a comparison of algorithms, because the arms train different words. |
| Probe on the **holdout** at fixed intervals | Nothing: the same items, never trained, the same schedule in every arm | The only unconfounded measure of the ordering method. It measures transfer, not understanding of a text. |

Rules that follow:

- Scheduled-card accuracy, the scheduler's own "retention" figure, streaks and
  review counts are **never** presented as evidence for an ordering.
- The holdout is the only unconfounded measure; it is reported with n, a
  confidence interval and an effect size, and labelled **association**.
- The fixed target set is reported beside it because it is the question the
  learner actually asks, with the explicit caveat that a deck that contains a
  text's words will recall them better by construction.

## 3. Hypotheses

Directions are stated before the data. Each hypothesis names the measure that
decides it and what would refute it.

**H1 (control).** Rank order beats rarest-first on the day-30 holdout for every
level. *Refuted if* rarest-first matches or beats rank order within the
interval. A harness that cannot show this cannot show anything; it is the
negative control.

**H2 (component ordering, #14).** For a beginner, component-clustered
introduction beats rank order on the day-30 holdout by at least 10 percentage
points, because shared characters give unseen words a foothold. The advantage
shrinks with level, because advanced learners already know the characters.
*Refuted if* the paired difference's CI includes 0, or if the advantage
disappears once review load is equalised.

**H3 (personal text, target).** A personal-text deck of size K recalls more of
its own text at day 30 than a frequency deck of size K. *Refuted if* the
paired difference on the text's words is ≤ 0. This is expected to be true by
construction and is not evidence for an algorithm; it quantifies the benefit
the learner is buying.

**H4 (personal text, transfer).** The personal deck does not beat the frequency
deck on the holdout at day 30, and may lose, because the text's vocabulary
covers fewer common characters per card. *Refuted if* the personal deck wins on
the holdout too — in which case the frequency baseline is weaker than assumed.

**H5 (helper cards, #15).** Each helper card raises cold-start recall of its
target word but consumes a session slot. The useful count is the largest number
whose marginal recall gain per review is still positive; beyond it, session
length grows and recall per minute falls. *Measured as* holdout and target
recall per review, with the number of helper cards as a factor (0, 1, 2, 3 per
new word). *Refuted if* the marginal gain is flat or negative at every count.

**H6 (dialogue hint, #13).** The hint raises the success rate at first exposure
but does not change day-30 holdout recall; it must not inflate apparent
retention. *Refuted if* hinted words retain worse at day 30 (pollution) — a
positive result for "hints are harmful" is also a decision-relevant result.

## 4. The deck-construction interface

Both sources are implementations of one contract, so an experiment can swap
them without changing the scheduler:

```text
Source     -> candidate words, each with a score and a provenance record
Ordering   -> a total order over candidates, given the learner's state
Deck       -> the first K candidates, minus exclusions
Exclusions -> the holdout, already-known items, words above a chosen level
```

The score is not necessarily a frequency: a personal text scores by its own
token count, a textbook by lesson order, a component ordering by shared
characters with the words already introduced. The contract is what makes the
comparison honest: the scheduler, the probe schedule and the deck size are held
constant, and only the order changes.

| Strategy (harness) | Score/order | Role |
|---|---|---|
| `frequency` | corpus count, descending | baseline |
| `personal` | the text's token count first, then corpus count | the treatment for Q2 |
| `component` | shared characters with the deck so far, tie-broken by count | the treatment for Q1 |
| `rare` | corpus count, ascending | negative control for H1 |

#13 and #15 are decorations on a card, not sources: they are factors in a
separate experiment with deck size and review load held constant, never mixed
into the same arm as the ordering comparison.

## 5. Holdout design

- **Pool.** 50–100 items per learner, assigned once. The harness uses 60 of the
  300-word table. Stratified across four frequency bands so the pool is not all
  rare words or all common ones.
- **Frozen.** The pool is selected at assignment and never reshuffled. Switching
  algorithms changes the queue, not the holdout. A new learner gets a new
  stratified pool from a recorded seed.
- **Never scheduled.** Holdout items are excluded from every queue for every
  algorithm by a database constraint, a queue filter and a test, not by
  convention.
- **Probes.** A separate probe queue presents each holdout item at days 1, 3,
  7, 14, 30 and 60. Probes are real reviews in the interface but are tagged
  `is_probe`, do not update FSRS memory, and are excluded from ordinary
  retention statistics and from the "known" flags that build decks.
- **Records.** `(user, word, algorithm_id, algorithm_version, probe_day, elapsed_days, rating, timestamp)`. The algorithm id and version are stored
  with every probe so a mid-experiment upgrade cannot be averaged away.
- **Baseline.** A day-0 probe (or an equivalent self-report) establishes prior
  knowledge. The primary analysis uses recall at day 30, and the day-0 probe
  lets the same word be compared with itself rather than across learners.
- **Contamination.** If a holdout word is ever scheduled or appears in a pasted
  text, the item is marked contaminated, excluded from the analysis, and the
  count is reported. A holdout that silently shrank is a holdout that lies.
- **Seeding.** Assignment and probe order are deterministic from a recorded
  seed, so the tests and the harness reproduce exactly.

## 6. Metrics

**Primary.** Holdout recall at day 30: `k/n`, a Wilson 95% interval, and the
paired difference against the baseline (`Δ` in percentage points) with a seeded
percentile bootstrap over items. n, k, Δ and both intervals travel with every
claim. Cohen's *h* may be reported as a secondary standardised effect size.

**Secondary.**

- Target-text recall at each interval (distinct words, with token weights).
- Token-weighted coverage: the share of the text's content-word tokens the deck
  contains. This is the quantity "how much of this chapter can I read?", and it
  is a property of the deck, not of memory.
- Cost: reviews per day, total reviews, new cards per day, and time on task if
  the client records it. An ordering that buys 10 points of recall for 50% more
  reviews has not obviously won.

**Never.** Accuracy or speed on scheduled cards, the scheduler's own retention
estimate, streak length, or "we shipped it and retention went up".

## 7. Sample size, precision and stopping rules

Precision for a single proportion at *p* ≈ 0.5:

| Holdout items | Wilson 95% half-width |
|---|---|
| 30 | ≈ ±18 pp |
| 60 | ≈ ±12 pp |
| 100 | ≈ ±10 pp |

Paired differences are narrower than that because the same items are compared
with themselves; the harness's bootstrap intervals at n = 60 land around ±5–9
pp depending on how many items disagree between arms. **A difference smaller
than about 10 pp at n = 60 is not resolvable**: report it as unresolved, not as
a trend.

Stopping rules, fixed in advance:

1. **Fixed horizon.** Six probe rounds, ending at day 60, or the last scheduled
   probe, whichever is later. No optional stopping: an early look that changes
   the decision turns the interval into a random variable.
1. **Primary endpoint.** Day 30 holdout recall. Day 60 is the durability check.
   Days 1, 3, 7 and 14 are descriptive.
1. **Pre-registered arms.** The strategies, their parameters and the target text
   are named before the first probe; arms are not added mid-run.
1. **Minimum data.** Fewer than 30 items at an interval, or fewer than 5
   discordant pairs in the paired comparison, prints **not enough data** and no
   preference.
1. **Multiple comparisons.** Six intervals times several arms means one CI will
   exclude zero by chance. The decision uses the pre-registered primary
   endpoint only; every other cell is descriptive. (The harness's own synthetic
   run has exactly one starred holdout cell out of 18 — it is chance, and the
   protocol must say so before looking.)
1. **Abandoned runs.** An interrupted run is reported as incomplete, with the
   number of items and probes actually observed. It is not silently dropped.
1. **Algorithm changes.** A version change starts a new segment; probe records
   keep the old version; the segments are not pooled.

## 8. Confounders

| Confounder | How it bites | Mitigation |
|---|---|---|
| Deck composition | The arms train different words, so target-text recall differs by construction | Measure it, label it compositional, and do not use it as evidence for the ordering method |
| Item difficulty | Holdout items differ in difficulty; arms that train shared characters look better for reasons unrelated to teaching | Stratify the pool, pair by item, report per-item outcomes |
| Genre mismatch | An encyclopedic frequency table is not daily speech; a novel is not news | Record the source and genre; generalise only within the genre tested |
| Study time and review load | A deck that needs more reviews gets more practice | Equal new cards/day and daily capacity; report reviews as a cost; equalise or model it |
| Prior knowledge | A "holdout" word may already be known | Day-0 probe; analyse change, not level; exclude words known at baseline from the primary pool |
| Probe practice | Each probe is a retrieval that teaches, so later probes are inflated | Identical probe counts per item in every arm; probes never update the scheduler |
| Text choice | The learner chooses the text, and motivation travels with it | Record why it was chosen; treat the choice as part of the treatment; repeat across texts |
| Learner state | Sleep, mood and time of day move daily accuracy | Probe at a fixed time; compare items within a day, not days |
| Algorithm drift | FSRS parameters or the code change mid-run | Freeze and record the version; segment the analysis |
| Helper cards and hints | #13 and #15 change deck size and session length | Separate experiments; hold K and review load constant |
| Leakage | A holdout word appears in a pasted text or a gloss | Flag and exclude the item; report the count |
| Ceiling and floor | Day-1 probes at 93% or day-60 probes at 0% carry little information | Report every interval; if the primary endpoint is at ceiling or floor, the pool is wrong |

## 9. Why this is association, not proof

- A single learner alternates conditions over time; anything that changes with
  time (season, motivation, the app's other changes) is correlated with the
  condition. That is a before/after association, not a causal estimate.
- The designs that would support causality are not available to one user:
  randomising learners to arms, or randomising items to matched halves and
  comparing like with like across many learners.
- The honest designs the app can run are: (a) item-level pairing on the
  holdout, which removes between-item variance but not time; (b) alternating
  weeks with the holdout frozen, analysed as a within-learner crossover with a
  period term; (c) a between-learner cohort comparison, which needs several
  users.
- Language: "was associated with", "we did not detect a difference", "the
  interval includes zero". Never "proves", "causes", "improves learning".
- The pre-registration and the analysis script are committed before the run;
  the numbers in the issue are the ones the script prints, not the ones that
  survived a filter.
- Shipping a change and watching a retention number rise is not evidence: the
  number is computed from the cards the scheduler chose to show.

## 10. The recommendation process

A pre-registered rule, applied to the primary endpoint and the cost metrics
together:

1. **Not enough evidence** if the holdout has fewer than 30 items at day 30,
   fewer than 5 discordant pairs, or a CI that includes 0 on the primary
   endpoint. This is a valid and expected outcome, not a failure.
1. **Personal-text mode becomes the default for pasted texts** only if, at
   day 30: target-text recall is at least 10 pp above the frequency deck with a
   CI excluding 0; holdout recall is not worse by more than 5 pp (CI lower bound
   above -5); review load is at most 1.2×; and at least two independent texts
   agree in direction.
1. **Component ordering becomes the default introduction order** only if it
   beats rank order on the day-30 holdout for beginners by at least 10 pp with
   a CI excluding 0, and costs at most 10% more reviews.
1. **Otherwise the frequency table stays the default.** It is the baseline, and
   a baseline that survives is a result.
1. **#13 and #15 stay opt-in** until their own experiments meet the same bar;
   neither may be bundled into the ordering comparison.
1. **Record the decision** in #17 with the commit, the seed, the data file hash
   and the interval. Defaults are reversible: a mode is a configuration flag,
   and a rollback is a flag change, not a migration.

## 11. The fixture and the harness

Committed under `research/`:

- `data/frequency-sample.tsv` — 300 content words with counts and pinyin,
  derived from the UD Chinese GSD Simplified treebank's train split.
- `data/personal-text.txt` — one 42-sentence essay, segmented, used as the
  "personal text".
- `data/PROVENANCE.md` — the source repositories and releases, SHA-256
  checksums, the exact commands, and the licence (CC BY-SA 4.0).
- `harness/ordering.rs` — a zero-dependency Rust program: `derive` builds the
  table, `text` extracts the essay, `simulate` runs the comparison and prints
  the tables. It needs no database, no network and no crate.

Reproduce the run below with:

```console
$ just research
# equivalent, without just:
$ nix develop -c rustc --edition 2021 -O research/harness/ordering.rs -o /tmp/ordering
$ /tmp/ordering simulate
```

The simulator's learner is an assumption, not a finding: power-law forgetting
`R(t) = (1 + t/9S)^-1`, first stability from frequency rank, ×1.6 growth, ×0.35
lapse, and a character-transfer term that is the only way an unscheduled word
can move. The tables it prints are a demonstration of the protocol's
arithmetic.

### The synthetic run (seed 42, deck 80, holdout 60, 60 days)

| Strategy | Cards | Last new card | Reviews | Text-token coverage |
|---|---|---|---|---|
| `frequency` | 80 | d15 | 528 | 10.8% |
| `personal` | 80 | d15 | 642 | 63.2% |
| `component` | 80 | d15 | 536 | 6.6% |
| `rare` | 80 | d15 | 625 | 2.4% |

Holdout recall at day 30, and the paired difference against `frequency`
(percentage points, bootstrap 95% CI over 60 items):

| Strategy | Holdout d30 | Δ vs frequency |
|---|---|---|
| `frequency` | 30.0% (18/60) | — |
| `personal` | 40.0% (24/60) | +10.0 [+3.3, +18.3] |
| `component` | 35.0% (21/60) | +5.0 [+0.0, +11.7] |
| `rare` | 31.7% (19/60) | +1.7 [+0.0, +5.0] |

Personal-text vocabulary recall at day 30 and day 60, against `frequency`:

| Strategy | Text d30 | Δ d30 | Text d60 | Δ d60 |
|---|---|---|---|---|
| `frequency` | 32.8% | — | 21.0% | — |
| `personal` | 54.8% | +22.0 [+15.1, +29.0] | 47.3% | +26.3 [+18.8, +33.3] |
| `component` | 32.8% | +0.0 [-2.7, +3.2] | 23.1% | +2.2 [-1.6, +5.9] |
| `rare` | 32.8% | +0.0 [-3.8, +3.8] | 21.5% | +0.5 [-3.8, +4.8] |

What this does **not** show:

- The learner is simulated. None of these numbers is evidence about a person,
  and they must not be quoted as a finding about learners.
- The `personal` deck's advantage on its own text is by construction: it
  contains those words. The useful reading is the trade-off — coverage of the
  text rises from 10.8% to 63.2%, and review load rises from 528 to 642 — not
  "personal ordering teaches better".
- The holdout cells are close together and the intervals are wide. One cell
  (`personal`, holdout, day 30) excludes zero out of 18 holdout comparisons.
  With 18 comparisons that is what chance looks like; the protocol's
  pre-registered primary endpoint is the defence.
- `rare`, the deliberately bad control, is *not* detected on the holdout. The
  holdout measures transfer, not usefulness, so it cannot be the only input to
  the default: coverage and review load are the other half, and the
  pre-registered decision rule names all three.
- The constants (growth, lapse, transfer weight) are assumptions. A different
  choice moves the numbers; that is precisely why the real evidence has to come
  from learners.

## 12. Limitations of this protocol

- One learner at a time; no randomisation to arms, so no causal claim.
- The frequency table is encyclopedic prose (as a stand-in for news), not
  spoken language; the personal text is a learner essay from a treebank. Both
  are honest fixtures, neither is the learner's actual material.
- The holdout measures transfer through shared characters only; it says nothing
  about comprehension of the text.
- Probes are retrieval practice and change memory; the harness ignores that,
  and the real protocol can only equalise it.
- Time on task is not recorded yet; review count is a proxy.
- FSRS parameters are fixed; an optimiser would change intervals mid-protocol
  and must be versioned like everything else.

## 13. What would change the answer

- Sixty holdout items over sixty days for at least two independent texts, with
  the day-30 primary endpoint and the cost metrics reported together.
- A between-learner comparison (two classes, randomised) for the ordering
  question, which is the only design that supports a causal claim.
- A direct measurement of character familiarity (a character pre-test), which
  would replace the harness's assumed transfer term with data.

## References

- Issues: #13 (dialogue hint), #14 (component ordering), #15 (helper cards),
  #16 (holdout evaluation), #17 (this protocol).
- Fixture: `research/data/frequency-sample.tsv`, `research/data/personal-text.txt`,
  `research/data/PROVENANCE.md`.
- Harness: `research/harness/ordering.rs`.
- Sources: Universal Dependencies `UD_Chinese-GSDSimp` r2.17 and
  `UD_Chinese-CFL` r2.17, both CC BY-SA 4.0.
- Scheduler: `crates/station-srs` (FSRS-6) and the open-spaced-repetition
  reference it implements.
