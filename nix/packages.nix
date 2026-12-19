# The builds, through crane rather than crate2nix: this workspace has one
# crate that compiles for wasm32 only, and a cross target is the one thing
# crate2nix does not do cleanly. One Cargo.lock either way, one derivation
# per crate, so an unchanged dependency is a store hit.
#
# The server's build excludes the app crate, and the app's targets
# wasm32-unknown-unknown; every host-side cargo command in the justfile and
# the hooks matches that split.
{
  inputs,
  lib,
  ...
}:
{
  perSystem =
    { pkgs, ... }:
    let
      # The toolchain from rust-toolchain.toml, which names wasm32 as a
      # target: one toolchain for both builds.
      toolchain = pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml;

      craneLib = (inputs.crane.mkLib pkgs).overrideToolchain toolchain;

      # Cargo files plus everything the sqlx macros read at compile time:
      # the committed offline query cache and the migration sources. crane's
      # own filter drops both, and a binary built without the migrations
      # compiles, starts, and silently migrates nothing.
      src = lib.cleanSourceWith {
        src = ../.;
        filter =
          path: type:
          craneLib.filterCargoSources path type
          || lib.hasInfix ".sqlx" path
          || lib.hasSuffix ".sql" path
          || lib.hasSuffix ".txt" path;
      };

      version = (lib.importTOML ../Cargo.toml).workspace.package.version;

      # The commit this build is made from, in the same seconds-since-epoch
      # the git flake reports. It is 1 for a dirty tree, which the server
      # renders as "Development build" — a release is built from a clean
      # commit, and that commit's time is the release's.
      releaseEpoch = inputs.self.lastModified or 1;

      # Everything both native builds share.
      common = {
        inherit src version;
        strictDeps = true;
        # The offline query cache is committed; no database in a sandbox.
        SQLX_OFFLINE = "true";
      };

      # The app crate is wasm-only; every native cargo command in this
      # workspace excludes it, and the wasm build selects it alone.
      nativeArgs = common // {
        cargoExtraArgs = "--locked --workspace --exclude station-app";
      };

      cargoArtifacts = craneLib.buildDepsOnly (
        nativeArgs
        // {
          pname = "station-deps";
        }
      );

      station-server = craneLib.buildPackage (
        nativeArgs
        // {
          pname = "station-server";
          inherit cargoArtifacts;
          # The OIDC round-trip test's handler builds a reqwest client, which
          # reads the CA store at construction and refuses to start without
          # one. The sandbox has no /etc/ssl/certs; give the check phase the
          # bundle the devshell gets.
          preCheck = ''
            export SSL_CERT_FILE="${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
          '';
          # Compile-time only, so the front page can say when this binary was
          # released. Deliberately not on buildDepsOnly: a new commit must
          # rebuild this crate and nothing else.
          STATION_RELEASE_EPOCH = toString releaseEpoch;
          meta = {
            description = "chinese.shine.town: the PWA, the JSON API, the agent-tutor pages";
            homepage = "https://chinese.shine.town";
            mainProgram = "station-server";
            license = with lib.licenses; [
              mit
              asl20
            ];
            platforms = lib.platforms.unix;
          };
        }
      );

      # The wasm half. Deps built for the target, the crate built once.
      wasmArgs = common // {
        CARGO_BUILD_TARGET = "wasm32-unknown-unknown";
        cargoExtraArgs = "--locked --package station-app";
      };

      wasmDeps = craneLib.buildDepsOnly (
        wasmArgs
        // {
          pname = "station-app-deps";
        }
      );

      # The CLI must match the crate pin exactly; wasm-bindgen refuses to
      # run against a wasm built by another point release. nixpkgs ships a
      # slightly older one, so this builds the pinned version from source —
      # deterministic, and one build shared by every use.
      wasmBindgen = pkgs.buildWasmBindgenCli rec {
        version = "0.2.130";
        src = pkgs.fetchCrate {
          pname = "wasm-bindgen-cli";
          inherit version;
          hash = "sha256-9Og1O/6/VC3sc5hBjoIWBErmLW2UHGMsTQO+6+m/dng=";
        };
        cargoDeps = pkgs.rustPlatform.fetchCargoVendor {
          inherit src;
          pname = "wasm-bindgen-cli";
          inherit version;
          hash = "sha256-j81sUf1m5yXU4FJfGj7GV+hdqVCV8mRmNb0QIsMCjqw=";
        };
      };

      station-app-wasm = craneLib.buildPackage (
        wasmArgs
        // {
          pname = "station-app-wasm";
          cargoArtifacts = wasmDeps;
          doCheck = false;
          installPhase = ''
            runHook preInstall
            mkdir -p $out
            cp target/wasm32-unknown-unknown/release/station-app.wasm $out/
            runHook postInstall
          '';
        }
      );

      # The browser-visible frontend: the wasm-bindgen glue plus the static
      # shell, laid out as the server serves them.
      frontend = pkgs.stdenv.mkDerivation {
        pname = "flashcard-station-frontend";
        inherit version;
        dontUnpack = true;
        nativeBuildInputs = [ wasmBindgen ];
        buildPhase = ''
          mkdir -p $out/icons
          # --out-name: the crate's binary is station-app.wasm, and the
          # static shell imports station_app.js; the name is the contract
          # between the two builds.
          wasm-bindgen --target web --out-name station_app \
            --out-dir $out ${station-app-wasm}/station-app.wasm
          cp ${../crates/station-app/web}/*.* $out/
          cp ${../crates/station-app/web}/icons/* $out/icons/
          # The narrated explainer at /how: a self-contained page exported
          # from the explainer workspace, with its own fonts and narration.
          cp -r ${../explainer} $out/how
        '';
        # No installPhase: buildPhase wrote to $out already.
        installPhase = "true";
        meta = {
          description = "The flashcard-station PWA, as static files";
          platforms = lib.platforms.unix;
        };
      };
    in
    {
      packages = {
        default = station-server;
        inherit station-server frontend;
      }
      // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
        image = pkgs.callPackage ./_image.nix {
          inherit station-server frontend version;
        };
      };

      checks = {
        inherit station-server frontend;

        # A green build says nothing about whether the binary starts.
        # --check-config parses and validates everything and exits before
        # opening a socket or a connection.
        station-server-starts =
          pkgs.runCommand "station-server-starts"
            {
              nativeBuildInputs = [ station-server ];
            }
            ''
              station-server serve \
                --bind=0.0.0.0:8080 --health-bind=0.0.0.0:9090 \
                --base-url=https://chinese.shine.town \
                --check-config
              touch $out
            '';

        # The migrations are embedded at compile time, and a build whose
        # source filter lost them still compiles and still starts — it just
        # migrates nothing. The SQL text is what lands in the binary; the
        # file name is not.
        migrations-embedded = pkgs.runCommand "migrations-embedded" { } ''
          grep -q "CREATE TABLE projects" ${station-server}/bin/station-server
          touch $out
        '';

        # The frontend's one invariant, checked where it is built: the glue
        # that index.html imports exists.
        frontend-boots = pkgs.runCommand "frontend-boots" { } ''
          grep -q station_app.js ${frontend}/index.html
          test -f ${frontend}/station_app.js
          test -f ${frontend}/manifest.webmanifest
          # The explainer travels with the frontend: its entry, manifest,
          # narration and a scene must all reach the image.
          test -f ${frontend}/how/index.html
          test -f ${frontend}/how/manifest.json
          test -f ${frontend}/how/narration.mp3
          test -f ${frontend}/how/scenes/s5_built.html
          test -f ${frontend}/how/fonts/lxgw-wenkai.woff2
          touch $out
        '';
      };

      apps.default = {
        type = "app";
        program = lib.getExe station-server;
        meta.description = "Serve chinese.shine.town";
      };
    };
}
