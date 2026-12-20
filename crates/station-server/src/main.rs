//! The binary: parse, validate, then serve or migrate.
//!
//! `--check-config` is answered before anything that needs a secret or a
//! socket, which is what lets CI feed the chart's rendered flags to a binary
//! with no key, no database and no provider.

mod agents;
mod api;
mod app;
mod cli;
mod device;
mod error;
mod exercises;
mod frontpage;
mod health;
mod jobs;
mod oidc;
mod order;
mod phrase;
mod plain;
mod session;
mod state;
#[cfg(test)]
mod testdb;

use std::process::ExitCode;

use clap::Parser;

use cli::{Args, Command};
use state::{AppState, Config};

/// The gateway model the service ships pointing at, overridable by flag.
pub const DEFAULT_LLM_MODEL: &str = "deepseek-v4.1-flash-1070";

/// The tracing default, overridable by STATION_LOG.
pub const DEFAULT_LOG: &str = "station_server=info,station_pipeline=info,tower_http=warn";

fn main() -> ExitCode {
    let args = Args::parse();

    // --check-config answers before anything that needs a secret, a socket
    // or a provider: it proves the flags parse and the one derived number
    // is in range, which is all the chart's CI check needs of it.
    if args.check_config {
        return match &args.command {
            Command::Migrate(_) => ExitCode::SUCCESS,
            Command::Serve(serve) => match validate(serve) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    report(&err);
                    ExitCode::FAILURE
                }
            },
        };
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|err| {
            eprintln!("error: starting tokio: {err}");
            std::process::exit(1);
        });
    let result = runtime.block_on(async {
        match &args.command {
            Command::Migrate(database) => migrate(database).await,
            Command::Serve(serve_args) => serve(serve_args).await,
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            report(&err);
            ExitCode::FAILURE
        }
    }
}

/// Applies the migrations and exits.
async fn migrate(database: &cli::DatabaseArgs) -> Result<(), error::StartupError> {
    cli::init_tracing(DEFAULT_LOG);
    let pool = station_store::connect(&database.url()?, database.database_max_connections).await?;
    station_store::migrate(&pool).await?;
    Ok(())
}

/// Everything a startup needs, in order: pool, gateway, scheduler, provider,
/// then the two listeners.
async fn serve(args: &cli::ServeArgs) -> Result<(), error::StartupError> {
    cli::init_tracing(&args.log);
    // The front page quotes the last rollout; with one replica and Recreate,
    // this process starting is that moment.
    frontpage::mark_rolled();

    let pool = station_store::connect(
        &args.database.url()?,
        args.database.database_max_connections,
    )
    .await?;
    if args.auto_migrate {
        station_store::migrate(&pool).await?;
    }
    // No global seed: an account's "Main" comes into being with the account,
    // on its first authenticated request.

    let scheduler = station_srs::Scheduler::fsrs6(args.desired_retention)?;
    let srs_algorithm = station_srs_components::Algorithm::parse(&args.srs_algorithm)
        .map_err(|err| error::StartupError::SrsAlgorithm(err.to_string()))?;

    // The gateway's key comes from the environment rig reads; failing here,
    // at startup, is a deployment missing its secret, and saying so is
    // clearer than failing at the first paste.
    let llm = station_pipeline::Llm::from_env(&args.llm_model, args.llm_max_tokens)?;

    let session_key = session_key(args)?;
    let client_secret = match &args.oidc.client_secret_file {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|source| {
            error::StartupError::ClientSecretFile {
                path: path.clone(),
                source,
            }
        })?),
        None => None,
    };
    let provider = oidc::discover(
        &args.oidc.issuer,
        &args.oidc.client_id,
        client_secret.map(|s| s.trim().to_owned()),
    )
    .await?;

    let base_url = url::Url::parse(&args.base_url)
        .map_err(|_| error::StartupError::NoEndpoint("base URL (STATION_BASE_URL)"))?;

    let state = AppState {
        pool: pool.clone(),
        llm,
        scheduler,
        config: Config {
            base_url: base_url.clone(),
            static_root: args.static_root.clone(),
            insecure_cookies: args.insecure_cookies,
            session_max_age_days: args.session_max_age_days,
            session_key,
            max_new_cards: args.max_new_cards,
            max_due_cards: args.max_due_cards,
            srs_algorithm,
            exercise_rating_window: args.exercise_rating_window,
            tutor_sentences: args.tutor_sentences,
            tutor_words: args.tutor_words,
            tutor_struggled_words: args.tutor_struggled_words,
            tutor_struggled_days: args.tutor_struggled_days,
            agent_phrase_hours: args.agent_phrase_hours,
            oidc: provider,
        },
    };

    tokio::spawn(health::serve(args.health_bind, pool.clone()));
    jobs::spawn(pool.clone(), state.llm.clone());
    exercises::spawn(pool, state.llm.clone());

    let listener = tokio::net::TcpListener::bind(args.bind).await?;
    tracing::info!("serving on {} (public: {base_url})", args.bind);
    axum::serve(listener, app::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// What `--check-config` proves: that the one derived numeric setting is in
/// range. Clap has already parsed everything else.
fn validate(args: &cli::ServeArgs) -> Result<(), error::StartupError> {
    station_srs::Scheduler::fsrs6(args.desired_retention)?;
    station_srs_components::Algorithm::parse(&args.srs_algorithm)
        .map_err(|err| error::StartupError::SrsAlgorithm(err.to_string()))?;
    Ok(())
}

/// The session-cookie key: from the mounted file a deployment gives, or
/// random in a development shell, where sessions die with the process.
fn session_key(args: &cli::ServeArgs) -> Result<[u8; 32], error::StartupError> {
    let Some(path) = &args.session_key_file else {
        let mut key = [0u8; 32];
        let _ = getrandom::fill(&mut key);
        return Ok(key);
    };
    let raw = std::fs::read(path).map_err(|source| error::StartupError::SessionKeyFile {
        path: path.clone(),
        source,
    })?;
    let Ok(key) = <[u8; 32]>::try_from(raw.as_slice()) else {
        return Err(error::StartupError::SessionKeyWrongSize {
            path: path.clone(),
            len: raw.len(),
        });
    };
    Ok(key)
}

/// Ctrl-C or SIGTERM: whatever is in flight finishes, then the process goes.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

/// Prints an error and everything underneath it, one indented line per cause.
fn report(err: &dyn std::error::Error) {
    eprintln!("error: {err}");
    let mut source = err.source();
    while let Some(cause) = source {
        eprintln!("  caused by: {cause}");
        source = cause.source();
    }
}
