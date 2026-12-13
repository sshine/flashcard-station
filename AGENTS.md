# flashcard-station

The PWA, the JSON API, and the agent-tutor pages for chinese.shine.town.
`CLAUDE.md` describes the workspace, the checks, and the code layout.

## Issue tracking

This repository uses GitHub Issues on `sshine/flashcard-station` as its task
tracker. The code and issues live on GitHub; images are pushed from this
machine to the registry the chart names.

- Use `gh` for all issue work: `gh issue list`, `gh issue view`, `gh issue create`,
  `gh issue comment`, `gh issue close`.
- One issue per action item. Use the repository's existing labels — `bug`,
  `enhancement`, `documentation`, `question` — and do not invent new labels.
- Record the plan in issues, not in a separate plan document.
- Close an issue when its acceptance criteria are met, with a comment that names
  the commit or command that proves it. If only part is done, comment with what
  remains and leave it open.
- Always pass `-R sshine/flashcard-station` or run from this repository.

## Git workflow

- No pull requests. Commit and push directly to `main`.
- Use conventional commit messages: `feat(scope): ...`, `fix(scope): ...`,
  `docs(scope): ...`, `chore(scope): ...`. Keep the subject short and use bullets
  in the body for the why.
- Before pushing, rebase on `origin/main` and push with `git push origin HEAD:main`.
  On a non-fast-forward, fetch and rebase again. Never force-push.
- Keep one logical change per commit.

## Commands and hooks

- This is a dendritic Nix flake. Enter the devshell with `nix develop`, or run a
  command that is not on `PATH` as `nix develop -c <command>`.
- `just ci` is the offline gate: tests, clippy, treefmt, and the committed sqlx
  cache. Nothing in it needs a database, a key, or a network. Run it before
  claiming something builds.
- `just test-db` runs the tests that need a database (ownership, legacy
  adoption, cross-owner 404s, the shared dictionary cache) against a throwaway
  one; those tests skip themselves under `just ci`.
- Every signed-in request resolves its provider subject to a `users` row and
  is scoped to that owner. Never accept an owner id from the client, and never
  answer another owner's id with anything but `NotFound`.
- The non-OIDC doors are capabilities, not sessions: `/auth/device` codes and
  `/a/{phrase}` URLs are hashed at rest, expire, are rate-limited and are
  read-only where they are not the login itself. Never log a code or phrase.
- `pre-commit` runs treefmt (nixfmt, rustfmt from the pinned toolchain, taplo,
  mdformat, yamlfmt, and prettier for CSS/JS/JSON) and betterleaks;
  `commit-msg` enforces conventional commits; `pre-push` runs deadnix, clippy
  for both the host workspace and `station-app` on wasm, the lock check, and
  the offline sqlx check.
- Never bypass hooks: no `--no-verify`, no uninstalling them, no rewriting the
  hook config to get a commit through. Fix the cause and commit again.
- If a hook reports a formatting change, review it and include it in the commit.
- A query changed without `just db-up && just sqlx-prepare` is a broken build,
  not a review comment. `just sqlx-check` verifies the committed cache.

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
