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
guard resolves the subject into a `CurrentUser` (creating the account, its
"Main" and adopting pre-migration data on first sight). Handlers pass its id
to `station-store`, which filters every owned query; another owner's id is a
`404`, never a `403`.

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

## Releasing

CI does not build. `just push` builds and pushes the image and the chart
from this machine (skopeo's and helm's own registry credentials do the
auth); a push to main then triggers the Forgejo Deploy workflow, whose one
job is to poke Keel so it rolls `:latest` without waiting for its poll.

## Commits

Conventional commit subjects (`feat:`, `fix:`, `chore:`, …) — the commit-msg
hook enforces it. The chart's version and the workspace's version move
together; `just bump 0.1.1` is the recipe.
