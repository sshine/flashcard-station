# station-srs-components

Experimental ordering for new study material: by what a word unlocks, not by how
often it occurs alone.

好 is common, but it is also a component of 你好, 好吃 and 爱好. Learning it
unlocks those, so it should come before a word of the same frequency that no
other word contains. The same argument recurses: 好 is 女 and 子, and 口 is a
semantic component of 吃 and 喝. This crate implements that intuition as a pure
function over a small dictionary and a learner's study set.

It does **not** schedule reviews. `station-srs` keeps FSRS-6 for that. This crate
only decides which unseen word or component the queue shows first.

## The score

For a word `w`:

```text
score(w) = freq(w)
         + α · Σ freq(c) for compounds c containing w
         + β · Σ value(ch) for the distinct characters ch of w
```

A compound is a word that contains `w` literally, or a word built from a
component `w`. The dictionary derives both: 你好 contains 好 as a substring, and
吃 contains 口 because 吃 decomposes into 口. The unit itself is never its own
compound.

`value` is recursive:

```text
value(u) = freq(u)
         + decay · Σ kind_weight(kind) · confidence · value(component)
```

with

| Kind | Default weight |
|---|---:|
| semantic | 1.0 |
| phonetic | 0.35 |
| structural | 0.1 |

Confidence is a per-edge prior in `0.0..=1.0`. A component that usually signals
meaning contributes more than one that does only sometimes. The recursion has a
cycle guard and a depth cap (`Config::max_depth`), so a cyclic or accidentally
deep graph still produces a finite score.

The default weights are a starting point, not a calibrated model. The experiment
is about the shape of the order, not a claim that `α = 0.25` and `β = 0.5` are
optimal.

## Component cards

A component is normally a grouping signal, not a card. 犭 must not be shown as an
abstract card before 猫, 狗 and 狼. A component card enters the queue only after
`Config::radical_threshold` (default 3) of its derived characters are in the
study set. Until then it appears in `Queue::hidden` with its progress, and the
words that contain it remain in the queue.

A text that is both a dictionary word and a component (女, 口) is always a word
card; the threshold is for components that have no standalone life.

## Helper cards

A hard word can show up to two helpers beside it. A helper is a foothold, never
a card: it is read-only, never queued and never reviewed. `helpers(target, candidates, decompositions)` picks them from the learner's own project
dictionary in this order:

1. **Shared character** — 牙刷 and 牙 for 牙膏. The word must be known or at least
   as frequent as the target; a rarer unknown word is not a foothold.
1. **Component** — a semantic or phonetic component of one of the target's
   characters, when the component is itself a dictionary word. Semantic edges
   come first.
1. **Related** — a word at the same HSK level, for the pattern rather than a
   shared character.

`Candidate::new(text, frequency)` plus `.with_hsk_level(level)` and
`.with_known(true)` describe one project word. `MAX_HELPERS` is 2, and the
selection is deterministic: the same dictionary and target always produce the
same list, and a target nothing can help returns an empty one.

The archive has **no character-decomposition table yet**. The server therefore
passes an empty decomposition list and gets the shared-character and HSK-band
paths only; the component path is implemented and tested but waits for radical
data. This is deliberate: no helper is invented from a guess about etymology.

## API

```rust
use std::collections::HashSet;

use station_srs_components::{
    Algorithm, Component, Decomposition, Dictionary, Ordering, Word,
};

let dictionary = Dictionary::new(
    [Word::new("好", 100.0), Word::new("你好", 80.0), Word::new("铁", 100.0)],
    [Decomposition::new(
        "好",
        [Component::semantic("女", 0.9), Component::semantic("子", 0.7)],
    )],
);
let ordering = Ordering::new(dictionary);

let queue = ordering.queue(
    ["好", "铁"],
    &HashSet::new(),
    Algorithm::Components,
);

assert_eq!(queue.items[0].text, "好");
```

The important pieces:

- `Word::new(text, frequency)` — one standalone frequency.
- `Decomposition::new(unit, components)` and `Component::semantic/phonetic/structural(unit, confidence)` — the component graph.
- `Dictionary::new(words, decompositions)` — builds the literal and component containment index. `Dictionary::with_compound` adds an edge neither rule finds.
- `Ordering::score(text)` — the raw score.
- `Ordering::component_value(unit)` — the recursive value, cycle-safe.
- `Ordering::component_status(component, studied)` — derived characters, progress, unlock state.
- `Ordering::queue(candidates, studied, algorithm)` — ordered `items` and `hidden` components.
- `Candidate::new(text, frequency)` and `helpers(target, candidates, decompositions)` — up to two helper cards for a hard word, with a kind and a reason.

Nothing here reads a clock, a database, an environment variable or a file. The
study set is a `HashSet<String>` argument, so one `Ordering` can serve every
user and every test is a function of its inputs.

## Switching the server over

The intended server-side switch is the environment variable named by
`ALGORITHM_ENV`:

```text
STATION_SRS_ALGORITHM=fsrs6       # current: standalone frequency only
STATION_SRS_ALGORITHM=components  # this crate
```

`Algorithm::parse` maps `fsrs6` (and `frequency`) to `Algorithm::Frequency`, and
`components` to `Algorithm::Components`. The server reads the environment; this
crate stays pure. A wiring looks like:

```rust
let algorithm = Algorithm::parse(&std::env::var(ALGORITHM_ENV).unwrap_or_default())
    .unwrap_or(Algorithm::Frequency);
let ordering = Ordering::new(dictionary);
let queue = ordering.queue(candidates, &studied, algorithm);
// Show queue.items in order; group the words under queue.hidden.
```

Review scheduling stays exactly as it is: take the chosen card and hand it to
`station_srs::Scheduler` when the learner reviews it.

## Limits

- **Frequency input.** There is no corpus, collocation or learner history in this
  crate. The numbers are whatever the caller supplies, and scores only compare
  within one dictionary.
- **Hand-curated decompositions.** The component graph and its confidences are
  priors, not learned. Bad edges produce plausible-looking but wrong orders.
- **No decomposition source yet.** Nothing in the archive stores a character's
  components, so the server's helper cards currently use shared characters and
  HSK bands only. The component path is ready when that table lands; it will
  not be guessed from etymology.
- **Confidence is per edge, not per learner.** It says how regular a component is
  in the language, not how well this learner knows it.
- **The score is not a memory model.** It says nothing about forgetting; that is
  FSRS's job.
- **Component cards are an experiment.** The threshold hides premature radical
  cards, but a component card is still a different kind of study item from a
  word.
- **No optimizer.** Unlike FSRS, there is no fitting procedure here yet.

## Tests

`tests/components.rs` holds the issue's fixture: 好/你好/好吃, 女/子, 口/吃/喝,
犭/猫/狗/狼, plus neighbouring words so compounding is visible. The tests cover
the acceptance criteria (好 over an equally frequent isolated word, 口 over 门,
low-confidence components, the radical threshold, the algorithm switch) and the
failure modes (cycles, depth cap, missing decomposition, an empty dictionary).
`tests/helpers.rs` holds the helper fixture: 牙膏/牙刷/牙, a semantic-before-
phonetic pair, the same-band fallback, the cap, determinism, and a target that
stands alone. The unit tests beside the code cover the index, confidence
clamping and the recursive value directly.

```console
$ cargo test -p station-srs-components
```
