//! The throwaway database the tests that need one share.
//!
//! `just ci` runs offline, so those tests are opt-in: without
//! `STATION_TEST_DATABASE_URL` they print why they skipped and return. The
//! `just test-db` recipe drops a dedicated database, sets the variable and
//! runs them; the e2e suite exercises the same paths over HTTP against its
//! own database.

use station_store::Pool;
use uuid::Uuid;

/// A migrated pool, or `None` when this run has no test database.
pub async fn pool() -> Option<Pool> {
    let url = match std::env::var("STATION_TEST_DATABASE_URL") {
        Ok(url) => url,
        Err(_) => return None,
    };
    let pool = station_store::connect(&url, 4).await.ok()?;
    station_store::migrate(&pool).await.ok()?;
    Some(pool)
}

/// Says which test did not run, and why.
pub fn skipped(what: &str) {
    eprintln!("skipping {what}: set STATION_TEST_DATABASE_URL (just test-db)");
}

/// A subject or project name unique to this test run, so repeated runs on one
/// database cannot collide.
pub fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}
