//! What the binary accepts, and what it refuses to start without.
//!
//! Every knob is a flag with an environment variable behind it. Secrets
//! arrive by file or by environment and never as a flag, because an argument
//! is visible in `kubectl describe pod` and in every process listing in the
//! container.

use std::{net::SocketAddr, path::PathBuf};

use clap::{Args as ClapArgs, Parser, Subcommand};

use crate::error::StartupError;

#[derive(Debug, Parser)]
#[command(version, about = "chinese.shine.town — a Chinese-learning station")]
pub struct Args {
    #[command(subcommand)]
    pub command: Command,

    /// Parse and validate everything, then exit without doing any of it.
    ///
    /// Global, so it can be appended to whatever the Helm chart renders.
    /// The chart and this binary are separate artifacts with no compiler
    /// between them, and this is what lets CI check that the flags one
    /// writes are the flags the other accepts. Nothing that needs a secret
    /// or a socket happens before this is answered.
    #[arg(long, global = true)]
    pub check_config: bool,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Serve the web service.
    Serve(Box<ServeArgs>),
    /// Apply any migrations the database is missing, then exit.
    Migrate(DatabaseArgs),
}

#[derive(Debug, Clone, ClapArgs)]
pub struct DatabaseArgs {
    /// A file holding the connection string.
    ///
    /// What a deployment uses: the cluster mounts the database secret's `uri`
    /// key and points this at it, so the password never becomes an argument.
    #[arg(
        long,
        env = "STATION_DATABASE_URL_FILE",
        conflicts_with = "database_url"
    )]
    pub database_url_file: Option<PathBuf>,

    /// The connection string itself. For a development shell.
    #[arg(long, env = "STATION_DATABASE_URL", hide_env_values = true)]
    pub database_url: Option<String>,

    /// A one-instance Postgres allows a hundred; this leaves room for psql.
    #[arg(long, env = "STATION_DATABASE_MAX_CONNECTIONS", default_value_t = 8)]
    pub database_max_connections: u32,
}

impl DatabaseArgs {
    /// Resolves the connection string, reading the file if that is where it
    /// lives.
    pub fn url(&self) -> Result<String, StartupError> {
        if let Some(path) = &self.database_url_file {
            let raw =
                std::fs::read_to_string(path).map_err(|source| StartupError::DatabaseUrlFile {
                    path: path.clone(),
                    source,
                })?;
            return Ok(raw.trim().to_owned());
        }
        self.database_url.clone().ok_or(StartupError::NoDatabase)
    }
}

#[derive(Debug, ClapArgs)]
pub struct ServeArgs {
    #[command(flatten)]
    pub database: DatabaseArgs,

    /// Apply missing migrations at startup. One replica, so nothing races.
    #[arg(
        long,
        env = "STATION_AUTO_MIGRATE",
        default_value_t = true,
        action = clap::ArgAction::Set,
    )]
    pub auto_migrate: bool,

    #[arg(long, env = "STATION_BIND", default_value = "0.0.0.0:8080")]
    pub bind: SocketAddr,

    /// Where the probes answer. A second port on purpose: /readyz queries
    /// the database and is not something to route from the internet.
    #[arg(long, env = "STATION_HEALTH_BIND", default_value = "0.0.0.0:9090")]
    pub health_bind: SocketAddr,

    /// The public name. What the agent pages link with, and what the PWA
    /// manifest and OIDC redirects are built on.
    #[arg(
        long,
        env = "STATION_BASE_URL",
        default_value = "https://chinese.shine.town"
    )]
    pub base_url: String,

    /// Where the built frontend lives. Served as-is, with index.html as the
    /// fallback, so the client-side router works from any bookmark.
    #[arg(
        long,
        env = "STATION_STATIC_ROOT",
        default_value = "/usr/share/flashcard-station"
    )]
    pub static_root: PathBuf,

    /// The model the pipeline talks to, on the OpenCode Go gateway. The
    /// gateway's key arrives by environment (`OPENCODE_API_KEY`), not here.
    #[arg(
        long,
        env = "STATION_LLM_MODEL",
        default_value = crate::DEFAULT_LLM_MODEL
    )]
    pub llm_model: String,

    /// The most output tokens one gateway answer may take: the model's own
    /// ceiling on OpenCode Go, which moves with the model. The gateway's
    /// default is 8,192, which a paste's sentence-and-word JSON overruns and
    /// is then cut off mid-string; the chart's `llm.maxTokens` sets this.
    #[arg(
        long,
        env = "STATION_LLM_MAX_TOKENS",
        default_value_t = station_pipeline::DEFAULT_LLM_MAX_TOKENS
    )]
    pub llm_max_tokens: u64,

    /// The FSRS scheduler's requested retention: the odds of recall a card
    /// is scheduled to still have when it next comes up.
    #[arg(long, env = "STATION_DESIRED_RETENTION", default_value_t = 0.9)]
    pub desired_retention: f64,

    /// Which new-word order to serve: `fsrs6` (the harvested order) or
    /// `components` (the experimental compounding order). Review scheduling
    /// stays FSRS-6 either way.
    #[arg(long, env = "STATION_SRS_ALGORITHM", default_value = "fsrs6")]
    pub srs_algorithm: String,

    #[command(flatten)]
    pub oidc: OidcArgs,

    /// A file holding the session-cookie signing key: 32 bytes of anything,
    /// the same file mounted in every replica.
    ///
    /// Absent in a development shell, a random key is generated at startup
    /// and sessions die with the process — fine locally, useless deployed,
    /// which is why the chart always mounts one.
    #[arg(long, env = "STATION_SESSION_KEY_FILE")]
    pub session_key_file: Option<PathBuf>,

    /// Days a session lasts.
    #[arg(long, env = "STATION_SESSION_MAX_AGE_DAYS", default_value_t = 30)]
    pub session_max_age_days: i64,

    /// Drop Secure from the session cookie, so plain-HTTP localhost works.
    #[arg(long, env = "STATION_INSECURE_COOKIES")]
    pub insecure_cookies: bool,

    /// New cards a training session introduces alongside the due ones.
    #[arg(long, env = "STATION_MAX_NEW_CARDS", default_value_t = 10)]
    pub max_new_cards: i64,

    /// Due cards a training session draws.
    #[arg(long, env = "STATION_MAX_DUE_CARDS", default_value_t = 200)]
    pub max_due_cards: i64,

    /// How many recent ratings the exercise word picker draws as squares.
    #[arg(long, env = "STATION_EXERCISE_RATING_WINDOW", default_value_t = 5)]
    pub exercise_rating_window: i64,

    /// How many sentences the agent-tutor page quotes.
    #[arg(long, env = "STATION_TUTOR_SENTENCES", default_value_t = 40)]
    pub tutor_sentences: i64,

    /// How many words the agent-tutor page lists.
    #[arg(long, env = "STATION_TUTOR_WORDS", default_value_t = 120)]
    pub tutor_words: i64,

    /// How many recently struggled words the agent-tutor page emphasises.
    #[arg(long, env = "STATION_TUTOR_STRUGGLED_WORDS", default_value_t = 12)]
    pub tutor_struggled_words: i64,

    /// How many days back the agent-tutor page looks for Again and Hard
    /// reviews.
    #[arg(long, env = "STATION_TUTOR_STRUGGLED_DAYS", default_value_t = 30)]
    pub tutor_struggled_days: i64,

    /// How many hours a recited-word agent link stays valid. Rotation is
    /// available at any time; this is only the default life of a phrase.
    #[arg(long, env = "STATION_AGENT_PHRASE_HOURS", default_value_t = 24)]
    pub agent_phrase_hours: i64,

    #[arg(long, env = "STATION_LOG", default_value = crate::DEFAULT_LOG)]
    pub log: String,
}

#[derive(Debug, Clone, ClapArgs)]
pub struct OidcArgs {
    /// The OIDC provider's issuer, with no trailing slash: its discovery
    /// document is read at startup from `<issuer>/.well-known/...`.
    ///
    /// Named `--oidc-issuer` rather than `--issuer`, so a deployment's
    /// arguments read as what they are.
    #[arg(
        long = "oidc-issuer",
        env = "STATION_OIDC_ISSUER",
        default_value = "https://zitadel.shine.town"
    )]
    pub issuer: String,

    /// The client this service is on the provider.
    #[arg(
        long = "oidc-client-id",
        env = "STATION_OIDC_CLIENT_ID",
        default_value = "flashcard-station"
    )]
    pub client_id: String,

    /// A file holding the client secret, when the provider wants one. A
    /// public client (PKCE, no secret) leaves this unset.
    #[arg(
        long = "oidc-client-secret-file",
        env = "STATION_OIDC_CLIENT_SECRET_FILE"
    )]
    pub client_secret_file: Option<PathBuf>,
}

/// Starts tracing on stderr.
///
/// `STATION_LOG` wins over `RUST_LOG`, so turning this service up does not
/// also turn up everything else sharing a shell.
pub fn init_tracing(default_log: &str) {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_env("STATION_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new(default_log));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use clap::CommandFactory as _;

    fn parse(argv: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(std::iter::once("station-server").chain(argv.iter().copied()))
    }

    #[test]
    fn the_command_line_is_internally_consistent() {
        Args::command().debug_assert();
    }

    #[test]
    fn check_config_is_accepted_after_every_subcommand() {
        for argv in [
            vec!["serve", "--check-config"],
            vec!["migrate", "--check-config"],
        ] {
            let args = parse(&argv).unwrap_or_else(|e| panic!("{argv:?}: {e}"));
            assert!(args.check_config);
        }
    }

    #[test]
    fn the_arguments_the_chart_renders_all_parse() {
        let args = parse(&[
            "serve",
            "--bind=0.0.0.0:8080",
            "--health-bind=0.0.0.0:9090",
            "--base-url=https://chinese.shine.town",
            "--static-root=/usr/share/flashcard-station",
            "--llm-model=deepseek-v4.1-flash-1070",
            "--llm-max-tokens=384000",
        ])
        .expect("the chart's arguments should parse");
        let Command::Serve(serve) = args.command else {
            panic!("the chart renders the serve command");
        };
        assert_eq!(serve.llm_max_tokens, 384_000);
        assert!(!args.check_config);
    }

    #[test]
    fn giving_both_a_database_url_and_a_file_is_refused() {
        let err = parse(&[
            "migrate",
            "--database-url=postgres://a/b",
            "--database-url-file=/run/db",
        ])
        .expect_err("two sources should conflict");
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn a_missing_database_url_says_where_to_put_one() {
        let args = DatabaseArgs {
            database_url_file: None,
            database_url: None,
            database_max_connections: 8,
        };
        let err = args.url().expect_err("no source");
        let message = err.to_string();
        assert!(message.contains("STATION_DATABASE_URL"), "{message}");
    }
}
