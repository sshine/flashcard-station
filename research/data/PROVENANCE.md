# Provenance of the research fixtures

Both fixtures are derived from Universal Dependencies treebanks. Both treebanks
are licensed **CC BY-SA 4.0**, and so are the derived files in this directory:
the table and the text are adaptations of CC BY-SA 4.0 material, distributed
under the same licence, with the attribution below.

## Sources

### Frequency table

- Repository: <https://github.com/UniversalDependencies/UD_Chinese-GSDSimp>
- Release: `r2.17` (Universal Dependencies 2.17)
- File: `zh_gsdsimp-ud-train.conllu`
- SHA-256: `956636fe612a1166e8b19e7413fee2e73d68231aca2f0455be2c616b947d629d`
- Raw URL:
  <https://raw.githubusercontent.com/UniversalDependencies/UD_Chinese-GSDSimp/r2.17/zh_gsdsimp-ud-train.conllu>
- Contents: 3997 sentences, 98,614 tokens of simplified Chinese, converted from
  the Chinese GSD treebank and manually corrected; encyclopedic prose
  (Wikipedia-derived articles).
- Attribution: the UD Chinese GSD Simplified treebank contributors, CC BY-SA
  4.0.

### Personal text

- Repository: <https://github.com/UniversalDependencies/UD_Chinese-CFL>
- Release: `r2.17`
- File: `zh_cfl-ud-test.conllu`
- SHA-256: `5eb666265585bc1cd1a04ea5ca2d94f2ddc6f00b782ae7dfe815e08504879923`
- Raw URL:
  <https://raw.githubusercontent.com/UniversalDependencies/UD_Chinese-CFL/r2.17/zh_cfl-ud-test.conllu>
- Contents: 451 sentences of essays written by learners of Mandarin, manually
  annotated by Keying Li with revisions by Herman Leung and John Lee at City
  University of Hong Kong.
- Attribution: Keying Li, Herman Leung and John Lee, UD Chinese CFL treebank,
  CC BY-SA 4.0.

## What was extracted

- **`frequency-sample.tsv`** — the 300 most frequent lemmas in the train split,
  counted over tokens tagged `NOUN`, `VERB`, `ADJ` or `ADV` whose form is one
  to four Han characters and not a proper noun. Columns: rank, word, pinyin,
  count, part of speech. 17,763 token occurrences. Counts are lemma
  occurrences, not corpus-wide frequencies, and the genre is encyclopedic
  prose, not speech.
- **`personal-text.txt`** — the essay `CFL_F_2`, all 42 sentences in order. Each
  sentence is a `#` comment with the treebank's `sent_id` and the raw text,
  then a line of the content words a learner would look up, separated by
  spaces. 288 content-word tokens, 186 distinct words.

The file checksums after derivation:

| File | SHA-256 |
|---|---|
| `frequency-sample.tsv` | `43ea6d15dba505366b0efb29acfcd7aa4119152f52c82727eb3aeaa63a89fe68` |
| `personal-text.txt` | `7528944d4d73e37e2faffdfd48cdbc74d827c868ac9e532be8a770c0bcb5a5a8` |

## Reproducing

The harness does the extraction, so the fixtures have no separate script:

```console
$ nix develop -c rustc --edition 2021 -O research/harness/ordering.rs -o /tmp/ordering

$ /tmp/ordering derive --conllu zh_gsdsimp-ud-train.conllu --top 300 \
    --source "Universal Dependencies UD_Chinese-GSDSimp r2.17, train split (zh_gsdsimp-ud-train.conllu)" \
    --out research/data/frequency-sample.tsv
wrote research/data/frequency-sample.tsv: 300 words, 11364 distinct content words in the source

$ /tmp/ordering text --conllu zh_cfl-ud-test.conllu --essay CFL_F_2 \
    --out research/data/personal-text.txt
wrote research/data/personal-text.txt: 42 sentences, 288 content-word tokens
```

## Known limitations

- The table is a **sample**: 300 entries from one encyclopedic corpus. Its top
  ranks are dates, classifiers and place-ish nouns (`年`, `个`, `月`, `位`),
  which is what a genre-weighted frequency table gives a beginner and part of
  why a personal text can be the better first deck. It is not a substitute for
  a spoken-frequency resource such as SUBTLEX-CH, which is not redistributable.
- Part-of-speech tags come from the treebank and carry its conventions (`位`
  tagged `VERB`, `等` tagged `NOUN`). They are informative, not authoritative.
- Pinyin comes from the treebank's `Translit` feature and is unreviewed: `地位`
  is glossed `dewèi` where a dictionary says `dìwèi`. Treat it as a hint, not an
  authority; the app's own enrichment is the source for real cards.
- The personal text is an essay by a learner of Mandarin, with learner errors.
  It is a real, coherent personal text, not the user's own material; a dogfood
  run should use an exported project instead.
- The pilot counts are lemma occurrences in a 98k-token sample; do not read
  ranks beyond the first few hundred as language-wide frequencies.
