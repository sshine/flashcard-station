# The development shell: everything `just` reaches for, and the environment
# the recipes assume. One shell for the whole workspace — the wasm target is
# in the toolchain file, not a separate shell.
{ inputs, ... }:
{
  imports = [ inputs.devshell.flakeModule ];
  perSystem =
    { config, pkgs, ... }:
    let
      # The e2e browser and runner; underscore-prefixed so import-tree leaves
      # it as a plain helper.
      playwright = import ./_playwright.nix {
        inherit pkgs;
        withChromium = false;
      };
    in
    {
      devshells.default = {
        packages = [
          (pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml)
          config.treefmt.build.wrapper
          config.hk-nix.package
          pkgs.deadnix
          # buildRustPackage gets this from stdenv; a bare `cargo build` here
          # needs a linker named on PATH.
          pkgs.stdenv.cc
          pkgs.git
          pkgs.just

          # `just db-*`: initdb, pg_ctl, createdb, psql. The server rather
          # than libpq, because the local database is started from this shell.
          pkgs.postgresql

          # `just migrate` and `just sqlx-prepare`.
          pkgs.sqlx-cli

          # `just seed-llm-token` and `just live-test`: the live gateway
          # test's key lives in the keyring.
          pkgs.secretspec

          # Pushing an image or a chart by hand, when CI is not the one
          # doing it.
          pkgs.skopeo
          pkgs.kubernetes-helm
          pkgs.yq-go
          pkgs.jq

          # Forgejo releases from a local run.
          pkgs.forgejo-cli
          pkgs.cacert

          # `just e2e`: the Playwright runner, with its browsers from the
          # store rather than a download step.
          playwright.playwright-test
        ];

        env = [
          {
            name = "RUST_BACKTRACE";
            value = "1";
          }
          {
            name = "SSL_CERT_FILE";
            value = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
          }
          # The wrapper already points here; naming it again keeps a bare node
          # and anything the tests spawn at the same store path.
          {
            name = "PLAYWRIGHT_BROWSERS_PATH";
            value = "${playwright.browsers}";
          }
          # The browsers come from the store, so Playwright's check for a
          # distribution it recognises has nothing useful to say.
          {
            name = "PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS";
            value = "true";
          }
          # Build against the committed query cache, not against whatever
          # DATABASE_URL happens to point at. Only `just sqlx-prepare` turns
          # this off, because regenerating the cache is the one thing that
          # genuinely needs a server.
          {
            name = "SQLX_OFFLINE";
            value = "true";
          }
          # The binary reads STATION_DATABASE_URL; sqlx-cli reads DATABASE_URL.
          # Both are set rather than one being made to understand the other.
          {
            name = "DATABASE_URL";
            value = "postgres://station:station@127.0.0.1:5433/station";
          }
          {
            name = "STATION_DATABASE_URL";
            value = "postgres://station:station@127.0.0.1:5433/station";
          }
          # A dev shell must not resolve to production.
          {
            name = "STATION_BASE_URL";
            value = "http://127.0.0.1:8080";
          }
          {
            name = "STATION_INSECURE_COOKIES";
            value = "true";
          }
        ];

        devshell.motd = "";
        devshell.startup.hk.text = config.hk-nix.shellHook;
      };

      # Helm and nothing else. The release workflow pushes the chart from
      # here so an empty-store runner does not fetch a Rust toolchain to run
      # `helm push`.
      devshells.chart = {
        packages = [
          pkgs.kubernetes-helm
          pkgs.yq-go
          pkgs.just
          pkgs.git
          # Publishing the Forgejo release is a chart-shell job: it needs the
          # packaged chart, not the Rust toolchain.
          pkgs.forgejo-cli
          pkgs.cacert
        ];
        env = [
          {
            name = "SSL_CERT_FILE";
            value = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
          }
        ];
        devshell.motd = "";
      };
    };
}
