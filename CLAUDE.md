## Building

Two targets: everything except `station-app` builds for the host;
`station-app` builds for `wasm32-unknown-unknown` only. Every host-side
cargo command needs `--workspace --exclude station-app`; the wasm check is
`cargo clippy -p station-app --target wasm32-unknown-unknown`.

The store's queries are compile-time checked against the committed `.sqlx/`
cache. Never edit it by hand: `just db-up && just sqlx-prepare` regenerates
it, `just sqlx-check` verifies it. A query changed without the cache is a
broken build, not a review comment.

## Checking work

`just ci` covers what the hooks run. Run it before claiming something
builds. The chart's flags are checked against the binary with
`just chart-args-check`; a CLI flag renamed without the chart is a
CrashLoopBackOff, and that check is what catches it before the push.

`just ci` is offline. The tests that need a database — two owners, legacy
adoption, cross-owner 404s, the shared dictionary cache — skip themselves
unless `STATION_TEST_DATABASE_URL` is set. `just test-db` drops a throwaway
database and runs them; `just e2e` exercises the same ownership rules over
HTTP, with a session per fixture subject.

## Multi-user

Every row belongs to one account. `users` is keyed by the provider's `sub`;
`projects.owner_id` and `words.owner_id` carry the owner downwards, with
`UNIQUE (owner_id, name)` and `UNIQUE (owner_id, hanzi)`. The session body is
`expiry:random-id:subject`, still HMAC-SHA256 over the whole body, and the
guard resolves the subject into a `CurrentUser` (creating the account and its
"Main" when the database has not seen the subject). Only a real OIDC sign-in
adopts the pre-migration archive; a session-first fixture gets an empty
workspace. Handlers pass the user's id to `station-store`, which filters every
owned query; another owner's id is a `404`, never a `403`.

`dictionary_cache` is the one deliberate exception: a global table of
synthetic lookups keyed by hanzi, with no user, project, sentence or
occurrence, so a word two people harvest is paid for once. Enrichment fills
from it before asking the model and writes both the cache and the user's row.
Migration `0005_multi_user` creates `users` and the cache, and gives the
pre-existing archive to `legacy-owner`, which the first real login adopts
exactly once.

Dialogue hints live in their own `word_hints` table (`0008_dialogue_hints`),
not in `reviews`. An opt-in analysis of a pasted conversation may name a word
with a signal, confidence and bounded evidence; the pipeline validates it
against the dialogue's own words before storing it. `hint_weight` in
`station-store` is the only scheduling rule: confidence decays linearly over
`HINT_DECAY_REVIEWS` (three) real reviews to zero, and it orders new words
only. It never changes FSRS math, error counts, retention, lapses or streaks.

Helper cards (`GET /api/projects/{id}/words/{word_id}/helpers`) are footholds
for a word that is still hard: up to two words from the owner's own dictionary,
picked by `station-srs-components::helpers` — shared character first, then a
semantic or phonetic component, then a word at the same HSK level. They are
read-only and never become cards, reviews or queue items. Components come from
`character_components` (migration 0010), a shared curated subset of Unihan IDS
and the Kangxi radicals with semantic/phonetic/structural roles and
confidence; the full `kIDS` import is the next expansion. The project
dictionary page expands each word to show them, and a training card shows the
same panel only behind a "Show hint" button, which the settings enable
(disabled by default); Keep and Dismiss are stored per word in the browser's
settings, and the session summary counts the cards that used a hint.
Keyboard-accessible and labelled "Hint, not a card".

The settings also carry a per-paste conversion preference — prefer Simplified,
prefer Traditional, or use any input — sent with `/api/projects/{id}/ingest`
and stored on the job (`0011_script_preference`). The slicing prompt asks the
model to write the words in the chosen script, and `station-pipeline`
normalizes the sentences and words with `hanconv` afterwards as the
deterministic backstop. `any` keeps the input's script.

## Login paths

OIDC is the primary door. `GET /auth/device` mints a pending login with a
hashed code and secret (Postgres, 5-minute TTL, one-time consume); a signed-in
browser approves it and the waiting browser polls `/auth/device/status` for its
session. `GET /agents` shows the owner five recited words and
`/a/<phrase>`; the phrase is read-only, expires (24 hours by default),
sets no cookie and cannot reach `/api`. Both paths live in
`crates/station-server/src/device.rs`, `phrase.rs` and
`crates/station-store/src/logins.rs`.

## Algorithms and measurement

Review scheduling is always FSRS-6 (`station-srs`). `STATION_SRS_ALGORITHM`
(and the chart's `training.srsAlgorithm`) chooses only the new-word order:
`fsrs6` keeps the harvested order, `components` uses
`station-srs-components` to prefer words that unlock compounds. The
`/api/holdout` endpoint keeps a frozen, stratified 50–100-word pool per user; probes at
1/3/7/14/30/60 days are tagged `is_probe` and excluded from cards, FSRS and
ordinary statistics. `docs/srs-comparison.md` is the protocol for comparing
orderings; `research/harness/ordering.rs` reproduces the table with
`just research`.

## Releasing

CI does not build. `just push` builds and pushes the image and the chart
from this machine (skopeo's and helm's own registry credentials do the
auth); a push to main then triggers the Forgejo Deploy workflow, whose one
job is to poke Keel so it rolls `:latest` without waiting for its poll.

## Commits

Conventional commit subjects (`feat:`, `fix:`, `chore:`, …) — the commit-msg
hook enforces it. The chart's version and the workspace's version move
together; `just bump 0.2.0` is the recipe.
