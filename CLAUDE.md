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

## Releasing

CI does not build. `just push` builds and pushes the image and the chart
from this machine (skopeo's and helm's own registry credentials do the
auth); a push to main then triggers the Forgejo Deploy workflow, whose one
job is to poke Keel so it rolls `:latest` without waiting for its poll.

## Commits

Conventional commit subjects (`feat:`, `fix:`, `chore:`, …) — the commit-msg
hook enforces it. The chart's version and the workspace's version move
together; `just bump 0.1.1` is the recipe.
