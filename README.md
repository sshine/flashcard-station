# flashcard-station

[chinese.shine.town](https://chinese.shine.town) — paste Chinese, slice it
into words, train the words.

A PWA plus a JSON API plus a set of pages written for visiting language
models. Paste a sentence, a novel chapter or a film's subtitles; a pipeline
reads it, cuts the Chinese into lexemes, archives it under a project, and
looks up every word the dictionary does not have yet. The words become
flashcards, scheduled by FSRS and rated the way Anki rates: Again, Hard,
Good, Easy.

Everyone who signs in has their own workspace: their projects, dumps,
sentences, dictionary, cards and reviews. Two people may each have a "Main"
and each harvest the same hanzi without seeing each other's row. What is
shared is a synthetic lookup cache — pinyin, gloss, character class, HSK
level — so the same word is paid for once while the dictionary stays
personal.

## The pipeline

One paste travels in phases, each announced as it finishes on the stream the
paste screen reads:

1. **Slice-and-dice** — the universal prompt classifies the paste; Chinese
   is segmented into sentences and its words cut out as lexemes, subtitle
   numbering and timestamps ignored. A paste with no Chinese ends here.
1. **Indexing** — the archive: the dump lands under a project, sentences as
   lines, words into the signed-in person's dictionary, and one occurrence
   row per word linking it back to the sentence, the dump and the project it
   came from. Every distinct word also joins the project's membership
   (`project_words`): the layer that says which words the project currently
   holds, and which an unload retires.
1. **Dialogue hints** — only when the paste was marked "This is a
   conversation I took part in". The sliced lines go back to the gateway,
   which names the words that show a difficulty signal — repeated, asked
   about, self-corrected, code-switched around, or avoided — with a bounded
   quote and a confidence. The answer is validated against the dialogue's own
   words; an invented word is dropped. A hint is a prior for ordering new
   words, never a review, and a failed analysis leaves the ingest successful.
1. **Enrichment** — every word the dictionary holds without pinyin is
   satisfied from the shared lookup cache where possible, and the rest are
   looked up in batches: pinyin, a short gloss, its character class, its HSK
   level. The answer fills the person's word row and the cache, so the same
   word is never paid for twice — by them or by anybody else.
1. **The report** — what the paste did, in one line.

A word only becomes a card when a training session first shows it, so
indexing a movie does not flood the deck with its whole vocabulary. The card
is one person's memory of the word, shared by every project that holds it: a
word trained in one film is known in the next, while each project keeps its
own review attribution. A dialogue hint puts a suspected-difficult word
earlier in that new pile while it has no real reviews; the weight decays to
zero after three reviews, and FSRS itself is untouched. A load can be
unloaded — pasted into the wrong project, or no longer part of the material —
which retires only the memberships that load keeps alive and hides its lines;
the words, cards and reviews stay for the restore.

## The screens

- `/` — the one entry, server-rendered plain HTML so an agent can read it:
  what the station is, the agent link, and the login state. Signed out it
  explains the station and offers the login; signed in it is the way into the
  workspace (open the app, flashcards, statistics, settings, log out).
- `/app` — the PWA (installable, offline shell): the workspace behind the
  login. It opens on the flashcards — the project picker, because entering the
  app should encourage training — with its own navigation between the
  flashcards, the paste screen, the statistics and the settings. The paste
  screen's checkbox says a paste is the learner's own conversation, which is
  the only way dialogue analysis runs. The settings choose a conversion
  preference (prefer Simplified, prefer Traditional, or use any input), which
  travels with each paste so the slicing prompt converts the words before
  they reach the dictionary.
  The fragments (`#paste`, `#projects`, `#stats`, `#settings`, …) are the
  screens' URLs. A project's dictionary expands each word to up to two helper
  cards — a shared character, a semantic or phonetic component from the shared
  `character_components` table, or a word at the same HSK level — labelled as
  a helper and never added to the training queue. A training card only offers
  the same helpers behind a "Show hint" button, and only when the setting
  enables it; Keep and Dismiss are remembered per word in the browser, and the
  session summary counts how many cards used a hint.
- `/agents`, `/agents/{project}` — the agent-tutor pages: unstyled plain
  HTML, written for a language model with web search that arrives looking
  for a job. The first page makes it a tutor and lists the signed-in
  person's projects; the second is its operating manual for one of them: the
  HSK rules, the words recent Again and Hard reviews say to emphasise, the
  project's vocabulary and its sentences. Both sit behind the session: they
  quote one person's vocabulary.
- `/how` — the narrated explainer, "How the station remembers": seven
  print-workbook chapters on the algorithms themselves — FSRS-6, the forgetting
  curve, dialogue hints, component ordering, helper cards and the holdout. It
  is public, needs no session, and ships with its own narration and font
  subsets (see [`explainer/README.md`](explainer/README.md)).
- `/auth/device` — sign in a second screen without a password: it shows a QR
  and a short code, a browser that is already signed in approves it, and the
  waiting browser receives its own session. Pending logins live in Postgres,
  so a rolling deploy does not lose one.
- `/a/{phrase}` — the read-only door for a visiting model: five words the
  signed-in owner recites, a URL that needs no login and sets no cookie, and
  an expiry (24 hours by default) after which it answers 410. It can only
  GET the agent pages, never the API. Each phrase is a new URL, which also
  cache-busts what a model might have read before.

The app and the agent pages sit behind OIDC (the cluster's Zitadel); the
front page, the device approval page and the recited agent URLs are reachable
without it. A session is a signed `expiry:random-id:subject` cookie; the
subject is the provider's `sub`, and it is what every request's owner is
resolved from.

## The crates

| Crate | What it is |
|---|---|
| `station-srs` | FSRS-6, pure, no I/O — the scheduler as its own subproject |
| `station-srs-components` | experimental ordering of new material by compounding and component value, and helper cards for hard words |
| `station-store` | the Postgres schema and every query, compile-time checked |
| `station-pipeline` | the phases, on the OpenCode Go gateway through rig |
| `station-server` | axum: the PWA, the API, the agent pages, the login |
| `station-app` | the Leptos CSR frontend, built for wasm32 only |

## Algorithms

Review scheduling is FSRS-6. The *order* new words appear in is switchable:

- `fsrs6` (default) keeps the order the archive harvested them in.
- `components` uses `station-srs-components` to prefer a word that unlocks
  compounds containing it (好 before 铁 when 你好 and 好吃 are present) and,
  when decomposition data exists, the components it is built from.

`STATION_SRS_ALGORITHM=components` (or the chart's `training.srsAlgorithm`)
selects it. To compare variants honestly, `/api/holdout` freezes a stratified
50–100-word pool per user that no algorithm schedules, probes it at fixed
intervals, and reports trained-versus-holdout recall with confidence intervals
and a minimum-sample guard. The protocol and a reproducible synthetic harness
are in `docs/srs-comparison.md` and `research/`; `just research` runs the
table. The holdout is an association, not proof.

Component data comes from `character_components`, a shared table seeded from
a curated subset of the Unihan IDS data and the Kangxi radical list. Each edge
has a semantic, phonetic or structural role and a confidence; the helper
selector prefers semantic components and never invents etymology. Importing
the full Unihan `kIDS` table is the next expansion, not a code change.

## Nix

```console
$ nix build .#station-server   # the API server
$ nix build .#frontend        # the PWA as static files
$ nix build .#oci-image        # docker-archive tarball running the server
$ nix flake check             # builds everything and runs the checks
```

Push the image and the chart (the release path; CI only pokes Keel):

```console
$ just push
```

Or by hand:

```console
$ nix build .#image -o image
$ skopeo copy docker-archive:image docker://git.shine.town/sshine/flashcard-station:0.2.0
```

The workspace has one crate (`station-app`) that compiles for
`wasm32-unknown-unknown` only; every host-side cargo command excludes it,
and the frontend's build wires its wasm up with a pinned `wasm-bindgen`.

## Development

```console
$ nix develop        # direnv: use flake
$ just db-up          # a throwaway Postgres on :5433
$ just ci            # everything the hooks check
$ just test-db       # every store test that needs a database
$ just run           # serve against the local database
```

- The queries are compile-time checked against the committed `.sqlx/` cache;
  `just sqlx-prepare` regenerates it (needs `just db-up`).
- The LLM is reached through the OpenCode Go gateway: `OPENCODE_API_KEY`,
  and `OPENCODE_GO_BASE_URL` when it is not the public one.

## Helm

```console
$ helm install flashcard-station chart/flashcard-station \
    --set postgres.existingSecret=flashcard-station-db-app \
    --set llm.existingSecret=flashcard-station-llm \
    --set sessionKey.existingSecret=flashcard-station-session-key
```

The chart is the workload and nothing else: the database and the route are
the cluster's business, declared beside the release. The cluster vendors the
chart by version (`charts.toml` in kubenix-cluster) and rolls the image with
Keel on `:latest`.

## Deferred

The tool-calling loop in the pipeline (each phase is a plain structured
prompt today), the FSRS optimizer that personalises the weights from the
`reviews` log, translation of non-Chinese pastes, and offline review sync
for the PWA. A dedicated personal-text deck builder — choose a text and get
a helper-annotated set in one action — is still not built; helpers are
attached to the cards of any project, and the dictionary page and training
session both show them.
