# flashcard-station

The PWA, the JSON API, and the agent-tutor pages for chinese.shine.town.
`CLAUDE.md` describes the workspace, the checks, and the code layout.

## Releasing: push the image yourself

**CI does not build or push anything.** The Forgejo workflows are not wired
up, and a green pipeline proves nothing about the registry — do not wait for
one, and do not trust a release that only exists as a git ref. A release is
what you push from this machine:

1. `just ci` — the offline checks (tests, clippy, treefmt, the committed
   sqlx cache). Nothing here needs a database, a key, or a network.
1. `just bump <version>` — moves the workspace version and the chart
   together, which `CLAUDE.md` explains.
1. `just push` — builds the image and pushes it to
   `git.shine.town/sshine/flashcard-station:latest` (plus `:<short-sha>`, and
   the version tag when on one) with skopeo, then pushes the chart to
   `git.shine.town/sshine/charts`. The registry credentials in
   `~/.config/containers/auth.json` do the auth; nothing else is needed.
1. Roll the deployment. Keel polls, but a release should be visible now:
   `kubectl rollout restart deployment/flashcard-station -n flashcard-station`.
   The pod's `imagePullPolicy: Always` on `:latest` pulls the image pushed in
   step 3.
1. If anything under `chart/` changed, copy `chart/flashcard-station` into the
   kubenix-cluster repository's `charts/flashcard-station`, run
   `nix build .#test` there, and `just service-deploy flashcard-station`.

Pushing git is bookkeeping for the humans; it is not the release. This clone
has no working git remote by default, and the deployment follows the registry
image, never a branch.

## Validating UI changes

Every change that touches `crates/station-app` or the static shell is checked
in a real browser before it is called done. The Playwright runner and its
Chromium come from this flake — `just e2e` — so there is no npm step, and the
same store browser runs on every machine.

- Add or update a test under `e2e/tests/` for the behaviour you changed. The
  session cookie is minted from the fixture key `just serve-e2e` writes, so no
  Zitadel login is needed; the server gets a throwaway database.
- Look at the screens, do not just trust a green run:
  `e2e/tests/visual.spec.ts` saves phone (390×844) and desktop (1440×900)
  screenshots to `.playwright-mcp/visual/`. Open them and check that the CSS
  and the browser build actually loaded.
- The Playwright agents (`playwright-test-{planner,generator,healer}`) and the
  test-runner MCP server are configured in `opencode.json`; the article is
  https://simonshine.dk/articles/agentic-playwright-testing-with-nix/.
- `just e2e` is not part of `just ci`: run it explicitly for UI work.

## Checking a release against the gateway

`just live-test` asks the real OpenCode Go gateway one question with the
chart's exact model and the key from the system keyring (`just seed-llm-token`
stores it). It is the one check no offline suite can make. See `CLAUDE.md`
for the rest of the checks and for the agent-facing publishing rules.
