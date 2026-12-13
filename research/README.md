# research

Offline research fixtures for the deck-construction question (#17). The protocol
is [`docs/srs-comparison.md`](../docs/srs-comparison.md); nothing here needs a
database, a network or a new crate.

| Path | What it is |
|---|---|
| `harness/ordering.rs` | Zero-dependency Rust: derive the table, extract the text, simulate a learner, compare orderings, print tables |
| `data/frequency-sample.tsv` | 300 content words with counts and pinyin, CC BY-SA 4.0 |
| `data/personal-text.txt` | One 42-sentence essay, segmented, CC BY-SA 4.0 |
| `data/PROVENANCE.md` | Sources, releases, checksums, commands, licence |

## Run it

```console
$ just research
```

or, without `just`:

```console
$ nix develop -c rustc --edition 2021 -O research/harness/ordering.rs -o /tmp/ordering
$ /tmp/ordering simulate
```

`simulate` accepts `--deck`, `--holdout`, `--seed`, `--new-per-day`,
`--review-capacity`, `--frequency`, `--text` and `--history-out` (a TSV of every
synthetic review). `--help` lists the other subcommands.

The harness is not part of `just ci`: it is a research fixture, not a gate.

## Rebuild the fixtures

The derivation commands, checksums and licences are in
[`data/PROVENANCE.md`](data/PROVENANCE.md). The short version, from the two
checked-out treebanks:

```console
$ /tmp/ordering derive --conllu zh_gsdsimp-ud-train.conllu --top 300 \
    --source "Universal Dependencies UD_Chinese-GSDSimp r2.17, train split" \
    --out research/data/frequency-sample.tsv
$ /tmp/ordering text --conllu zh_cfl-ud-test.conllu --essay CFL_F_2 \
    --out research/data/personal-text.txt
```

## Honesty rules

- The holdout is the only unconfounded measure in the protocol. The harness's
  synthetic numbers validate the harness, not the hypothesis.
- Accuracy on scheduled cards is not evidence: the scheduler chose what to show.
- Report n, rates, intervals and effect sizes, or say "not enough evidence".
