image_name := "git.shine.town/sshine/flashcard-station"
chart := "chart/flashcard-station"
# Under charts/ rather than beside the image: helm push appends the chart
# name, which is also the image name, so both would write tags into one OCI
# repository.
chart_registry := "oci://git.shine.town/sshine/charts"

pgdata := justfile_directory() / ".pgdata"
pgport := "5433"
migrations := "crates/station-store/migrations"

_list:
    @just --list --unsorted

# Format every file treefmt knows
fmt:
    treefmt

# Check formatting without changing anything
fmt-check:
    treefmt --fail-on-change --no-cache

# Run clippy over everything: the host-side workspace, then the one crate
# that compiles for the browser
lint:
    cargo clippy --workspace --exclude station-app --all-targets -- -D warnings
    cargo clippy --package station-app --target wasm32-unknown-unknown -- -D warnings

# Run the tests (none need a database; the store's queries are checked
# against the committed offline cache)
test:
    cargo test --workspace --exclude station-app --all-features

# The tests that need a database: two owners, cross-owner 404s, legacy
# adoption, the shared dictionary cache, cross-project isolation, shared word
# memory, and unload/restore. They skip themselves when
# STATION_TEST_DATABASE_URL is unset, which is how `just ci` stays offline;
# this drops a throwaway database and runs them one at a time, because the
# adoption test owns the legacy account while it runs.
test-db: db-up
    #!/usr/bin/env bash
    set -euo pipefail
    psql -h 127.0.0.1 -p 5433 -U postgres -d postgres -q \
      -c "drop database if exists station_test" \
      -c "create database station_test owner station"
    export STATION_TEST_DATABASE_URL=postgres://station:station@127.0.0.1:5433/station_test
    cargo test -p station-store --tests -- --test-threads=1
    cargo test -p station-pipeline --lib -- --test-threads=1
    cargo test -p station-server --bin station-server -- --test-threads=1

# The e2e server Playwright starts: a throwaway database, a fixture session
# key the tests mint their cookie with, the built frontend, plain HTTP so the
# browser may hold the cookie, and a mock gateway instead of the LLM — the
# suite is repeatable and needs no key.
serve-e2e:
    #!/usr/bin/env bash
    set -euo pipefail
    just db-up >/dev/null
    psql -h 127.0.0.1 -p 5433 -U postgres -d postgres -q \
      -c "drop database if exists station_e2e" \
      -c "create database station_e2e owner station"
    mkdir -p .e2e
    # 32 bytes the tests sign a session cookie with. Minted per run, never
    # committed; the file is in .gitignore.
    printf '0123456789abcdef0123456789abcdef' > .e2e/session-key
    static=$(nix build .#frontend --no-link --print-out-paths)
    MOCK_DELAY_MS=5000 MOCK_BIND=127.0.0.1:8090 \
        cargo run -q -p station-server --example mock-gateway &
    mock=$!
    trap 'kill $mock 2>/dev/null' EXIT INT TERM
    STATION_DATABASE_URL=postgres://station:station@127.0.0.1:5433/station_e2e \
    OPENCODE_API_KEY=e2e-fixture \
    OPENCODE_GO_BASE_URL=http://127.0.0.1:8090 \
        cargo run -p station-server -- serve \
          --bind 127.0.0.1:8081 \
          --health-bind 127.0.0.1:8082 \
          --base-url http://127.0.0.1:8081 \
          --static-root "$static" \
          --oidc-issuer https://zitadel.shine.town \
          --oidc-client-id e2e \
          --session-key-file .e2e/session-key \
          --llm-model e2e \
          --insecure-cookies

# Browser tests, from the flake's Playwright. Playwright starts serve-e2e
# itself; the same store browser runs here and in CI.
e2e *args:
    playwright test -c e2e/playwright.config.ts {{args}}

# The same browser tests against the live site, with the real gateway: a
# session key from the cluster mints the cookie, and a throwaway project is
# created and deleted around each test. Needs LIVE_SESSION_KEY_B64 and
# LIVE_BASE_URL (defaults to https://chinese.shine.town).
live-e2e *args:
    playwright test -c e2e/playwright.live.config.ts {{args}}

# Put the OpenCode Go key into the keyring, for `just live-test`
seed-llm-token:
    secretspec set STATION_LLM_TOKEN --provider keyring \
        --reason "store my own gateway key for the live test"

# Run the live gateway test: the key from the keyring, the model from the
# chart — the exact pair the deployment uses, which no offline suite can
# check. Never part of `just test` or `just ci`: the test itself is
# #[ignore]d, and this is the only door in.
live-test:
    #!/usr/bin/env bash
    set -euo pipefail
    key=$(secretspec get STATION_LLM_TOKEN --provider keyring \
        --reason "run the live gateway test with my own key")
    model=$(yq '.llm.model' chart/flashcard-station/values.yaml)
    # One at a time: these call the real gateway, and parallel tests make a
    # rate-limited reply look like a chunking or repair failure.
    OPENCODE_API_KEY="$key" STATION_LIVE_MODEL="$model" \
        cargo test -p station-pipeline --test live -- --ignored --nocapture --test-threads=1

# Build release
build:
    cargo build --release --workspace --exclude station-app

# Build the wasm frontend into target/, for poking at by hand
build-web:
    cargo build --release --package station-app --target wasm32-unknown-unknown

# Generate documentation
doc *args='':
    cargo doc --no-deps --workspace --exclude station-app {{ args }}

# Verify Cargo.lock is in step with the manifests
lock-check:
    cargo metadata --locked --format-version 1 > /dev/null

# Bump the version in the manifests and chart, then regenerate Cargo.lock
bump version:
    #!/usr/bin/env bash
    set -euo pipefail

    # Hand-written versions live in three places: [workspace.package], the
    # station-* pins in [workspace.dependencies], and the chart's
    # version/appVersion. Cargo.lock derives from them, so this edits the
    # three and regenerates the one.
    version={{ quote(version) }}
    # Release tags carry a `v`; accept both `just bump 0.1.1` and `just bump v0.1.1`.
    version="${version#v}"
    if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
      echo "not a semantic version: $version" >&2
      exit 1
    fi

    # Section-scoped: an unanchored s/version/ would also rewrite the
    # dependency versions in [workspace.dependencies], which are other projects'.
    sed -i -E \
      "/^\[workspace\.package\]/,/^\[/ s/^version = \"[^\"]*\"/version = \"$version\"/" \
      Cargo.toml
    sed -i -E \
      "/^\[workspace\.dependencies\]/,/^\[/ s/^(station-[a-z-]+ = [{] version = \")[^\"]*/\1$version/" \
      Cargo.toml

    # appVersion is the image tag the chart deploys when values.yaml leaves tag
    # empty, so it has to name the release being tagged.
    sed -i -E \
      "s/^version: .*/version: $version/; s/^appVersion: .*/appVersion: \"$version\"/" \
      chart/flashcard-station/Chart.yaml

    # Cargo.lock records the members' versions; cargo rewrites those entries
    # without resolving any third-party dependency again.
    cargo metadata --format-version 1 > /dev/null

    git diff --stat -- Cargo.toml Cargo.lock chart/flashcard-station/Chart.yaml
    echo "bumped to $version"

# Verify the committed .sqlx/ cache still expands every query! macro
sqlx-check:
    SQLX_OFFLINE=true cargo check --workspace --exclude station-app --all-targets

# Run CI checks locally
ci: fmt-check lint test sqlx-check doc build lock-check
    @echo "All CI checks passed!"

# --- research -----------------------------------------------------------------

# Compare deck orderings over a synthetic learner (docs/srs-comparison.md).
# A research fixture, not a gate: no database, no network and no crate, so it
# stays out of `just ci`. Pass flags through: `just research -- --seed 7`.
research *args:
    #!/usr/bin/env bash
    set -euo pipefail
    out=$(mktemp -d)
    trap 'rm -rf "$out"' EXIT
    rustc --edition 2021 -O research/harness/ordering.rs -o "$out/ordering"
    "$out/ordering" simulate {{ args }}

# --- local database -----------------------------------------------------------

# A recipe rather than a devshell startup hook: a hook would start a server on
# every direnv reload and every subshell and leave it running after the
# terminal closed. Port 5433 rather than 5432 so a system Postgres can sit
# beside it.

# Start a Postgres in .pgdata/ on port 5433
db-up:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ ! -d "{{ pgdata }}/base" ]; then
      initdb --pgdata "{{ pgdata }}" --username postgres \
        --auth trust --encoding UTF8 --no-locale
    fi
    if ! pg_ctl --pgdata "{{ pgdata }}" status >/dev/null 2>&1; then
      pg_ctl --pgdata "{{ pgdata }}" --log "{{ pgdata }}/server.log" \
        --options "-p {{ pgport }} -k {{ pgdata }} -c listen_addresses=127.0.0.1" \
        --wait start
    fi
    psql -h 127.0.0.1 -p {{ pgport }} -U postgres -tAc \
      "select 1 from pg_roles where rolname = 'station'" | grep -q 1 \
      || createuser -h 127.0.0.1 -p {{ pgport }} -U postgres --createdb station
    psql -h 127.0.0.1 -p {{ pgport }} -U postgres -tAc \
      "select 1 from pg_database where datname = 'station'" | grep -q 1 \
      || createdb -h 127.0.0.1 -p {{ pgport }} -U postgres --owner station station
    psql -h 127.0.0.1 -p {{ pgport }} -U postgres -q -c \
      "alter role station with password 'station'"
    echo "postgres up on {{ pgport }}; DATABASE_URL is already set in the devshell"

# Stop the local Postgres
db-down:
    pg_ctl --pgdata "{{ pgdata }}" --mode fast --wait stop

# Throw the local database away and rebuild it from the migrations
db-reset:
    -just db-down
    rm -rf "{{ pgdata }}"
    just db-up
    just migrate

# Open a psql against the local database
psql *args:
    psql "$DATABASE_URL" {{ args }}

# Apply the migrations to $DATABASE_URL
migrate:
    sqlx migrate run --source {{ migrations }}

# Add a migration: `just migration add-review-notes`
migration name:
    sqlx migrate add --source {{ migrations }} {{ name }}

# Regenerate the committed .sqlx/ offline query cache (needs `just db-up`;
# runs with the cache deliberately out of the way)
sqlx-prepare: db-up migrate
    SQLX_OFFLINE= cargo sqlx prepare --workspace -- --all-targets

# --- running ------------------------------------------------------------------

# Run the service against the local database
run *args:
    cargo run -p station-server -- serve {{ args }}

# --- image --------------------------------------------------------------------

# Build the OCI image (a script that streams a tarball on stdout)
image:
    nix build .#image -o image

# Build the image and load it into the local docker daemon
image-load: image
    ./image | docker load

# SKOPEO_DEST_CREDS ("user:token") is consumed when set; absent, skopeo falls
# back to ambient auth from ~/.config/containers/auth.json.

# Push the image as :latest, :<short-sha>, and :<tag> when on a tag
image-push: image
    #!/usr/bin/env bash
    set -euo pipefail
    args=()
    if [ -n "${SKOPEO_DEST_CREDS:-}" ]; then
      args=(--dest-creds "$SKOPEO_DEST_CREDS")
    fi
    tags="latest $(git rev-parse --short HEAD)"
    if git describe --exact-match --tags HEAD >/dev/null 2>&1; then
      tags="$tags $(git describe --exact-match --tags HEAD | sed 's/^v//')"
    fi
    # streamLayeredImage writes the tarball to stdout rather than the store,
    # so this re-runs the stream per tag instead of materialising a few
    # hundred MB.
    for tag in $tags; do
      echo "pushing {{ image_name }}:$tag"
      ./image | skopeo copy --insecure-policy "${args[@]}" \
        docker-archive:/dev/stdin "docker://{{ image_name }}:$tag"
    done

# --- release ------------------------------------------------------------------

# Build and push the image and the chart from this machine. CI does not
# build anything: its one job is to poke Keel after a push to main, and the
# release path is here, where the registry credentials already live in
# skopeo's and helm's own configs.
push: image-push chart-push

# --- chart --------------------------------------------------------------------

# Lint the chart, and fail on any object that renders without a namespace
chart-lint:
    #!/usr/bin/env bash
    set -euo pipefail
    helm lint {{ chart }} \
      --set postgres.existingSecret=lint \
      --set llm.existingSecret=lint \
      --set sessionKey.existingSecret=lint
    helm template lint-release {{ chart }} \
      --set postgres.existingSecret=lint \
      --set llm.existingSecret=lint \
      --set sessionKey.existingSecret=lint > /dev/null
    # Every object must state its namespace. `helm install` supplies one,
    # but kubenix renders the chart and applies the manifest itself, so an
    # object without one is created wherever kubectl happens to point. Every
    # optional template is switched on here, because the one that regresses
    # is the one nothing renders by default.
    missing=$(helm template ns-check {{ chart }} --namespace ns-check \
      --set postgres.existingSecret=lint \
      --set llm.existingSecret=lint \
      --set sessionKey.existingSecret=lint \
      --set serviceAccount.create=true \
      --set serviceMonitor.enabled=true \
      --set oidc.clientSecret.existingSecret=lint \
      | yq --no-doc 'select(.metadata.namespace == null) | .kind + "/" + .metadata.name')
    if [ -n "$missing" ]; then
      echo "these objects render without a namespace:" >&2
      echo "$missing" >&2
      exit 1
    fi

# The chart and the binary are separate artifacts with no compiler between
# them, so without this a renamed flag ships and is discovered as a
# CrashLoopBackOff.

# Feed the chart's rendered arguments to the binary, and fail if it rejects
# them
chart-args-check:
    #!/usr/bin/env bash
    set -euo pipefail
    workdir=$(mktemp -d)
    trap 'rm -rf "$workdir"' EXIT

    # nix build rather than cargo build: the release job builds this same
    # derivation for the image, so here it is a store hit.
    binary="$(nix build .#station-server --no-link --print-out-paths)/bin/station-server"

    helm template check {{ chart }} --namespace check \
      --set postgres.existingSecret=check \
      --set llm.existingSecret=check \
      --set sessionKey.existingSecret=check \
      --set oidc.clientSecret.existingSecret=check > "$workdir/rendered.yaml"

    for kind in containers initContainers; do
      mapfile -t argv < <(yq --no-doc \
        "select(.kind == \"Deployment\") | .spec.template.spec.$kind[0] | (.command[], .args[])" \
        "$workdir/rendered.yaml")
      [ "${#argv[@]}" -gt 0 ] || { echo "no $kind args rendered" >&2; exit 1; }
      printf '%s renders:\n' "$kind"
      printf '  %s\n' "${argv[@]}"
      # The first element is the binary path inside the image; drop it and
      # hand the rest to the binary that is actually here.
      "$binary" "${argv[@]:1}" --check-config
    done

# Package the chart into dist/
chart-package: chart-lint chart-args-check
    rm -rf dist && mkdir -p dist
    helm package {{ chart }} --destination dist

# Push the chart to the OCI registry (HELM_REGISTRY_USER/PASSWORD in CI)
chart-push: chart-package
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "${HELM_REGISTRY_PASSWORD:-}" ]; then
      echo "$HELM_REGISTRY_PASSWORD" | helm registry login git.shine.town \
        --username "${HELM_REGISTRY_USER:-forgejo_admin}" --password-stdin
    fi
    helm push dist/*.tgz {{ chart_registry }}

# FORGEJO_TOKEN needs write:repository. The local runner exports it from the
# repository secret only for the job; a by-hand run can pass it in the shell.

# Create or update the Forgejo release for a tag and attach the packaged chart.
release tag:
    #!/usr/bin/env bash
    set -euo pipefail
    host="${FORGEJO_URL:-https://git.shine.town}"
    repo="${FORGEJO_REPO:-sshine/flashcard-station}"
    : "${FORGEJO_TOKEN:?set FORGEJO_TOKEN to a token with write:repository}"
    command -v fj >/dev/null || { echo "fj is not on PATH" >&2; exit 1; }

    if ! compgen -G "dist/*.tgz" >/dev/null; then
      just chart-package
    fi

    # Keep the release token out of the real fj login. A throwaway HOME also
    # makes this recipe safe to repeat: the temp keys file disappears on exit.
    home=$(mktemp -d)
    trap 'rm -rf "$home"' EXIT
    export HOME="$home"
    # fj follows XDG_DATA_HOME/XDG_CONFIG_HOME when set. Pin both at the temp
    # home too, or this would overwrite the real fj login on such a host.
    export XDG_DATA_HOME="$home/.local/share"
    export XDG_CONFIG_HOME="$home/.config"
    printf '%s' "$FORGEJO_TOKEN" | fj auth add-token --host "$host"

    body="Local release $tag, built by forgejo-local-runner in a disposable microVM."
    if fj release view "$tag" --by-tag -H "$host" -r "$repo" >/dev/null 2>&1; then
      fj release edit "$tag" -H "$host" -r "$repo" --body "$body"
    else
      fj release create "$tag" --tag "$tag" -H "$host" -r "$repo" --body "$body"
    fi

    for asset in dist/*.tgz; do
      [ -e "$asset" ] || continue
      if fj release asset create "$tag" "$asset" -H "$host" -r "$repo" 2>/dev/null; then
        echo "uploaded $(basename "$asset")"
      else
        echo "kept existing asset $(basename "$asset")" >&2
      fi
    done

# Clean build artifacts
clean:
    cargo clean
    rm -rf dist image
