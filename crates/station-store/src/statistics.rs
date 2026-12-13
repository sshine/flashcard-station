//! The statistics page: the totals, each project's progress, the reviews per
//! day and the streak they make.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Totals {
    pub words: i64,
    pub trained: i64,
    pub cards: i64,
    pub due: i64,
    pub reviews: i64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ProjectStats {
    pub project_id: Uuid,
    pub name: String,
    pub words: i64,
    pub trained: i64,
    pub unencountered: i64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Day {
    pub date: chrono::NaiveDate,
    pub reviews: i64,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Streak {
    pub current: i64,
    pub longest: i64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Statistics {
    pub totals: Totals,
    pub projects: Vec<ProjectStats>,
    pub daily: Vec<Day>,
    pub streak: Streak,
}

/// Everything the statistics page shows, in one snapshot, counted over the
/// caller's own projects and nothing else.
pub async fn statistics(
    pool: &PgPool,
    owner_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Statistics, StoreError> {
    let totals = sqlx::query_as!(
        Totals,
        r#"SELECT
             (SELECT COUNT(DISTINCT pw.word_id) FROM project_words pw
              JOIN projects p ON p.id = pw.project_id
              WHERE p.owner_id = $2 AND pw.retired_at IS NULL) AS "words!",
             (SELECT COUNT(*) FROM cards c WHERE c.user_id = $2) AS "trained!",
             (SELECT COUNT(*) FROM cards c WHERE c.user_id = $2) AS "cards!",
             (SELECT COUNT(*) FROM cards c
              WHERE c.user_id = $2 AND c.due <= $1
                AND EXISTS (SELECT 1 FROM project_words pw
                            JOIN projects p ON p.id = pw.project_id
                            WHERE p.owner_id = $2 AND pw.word_id = c.word_id
                              AND pw.retired_at IS NULL)) AS "due!",
             (SELECT COUNT(*) FROM reviews r
              JOIN projects p ON p.id = r.project_id
              WHERE p.owner_id = $2 AND NOT r.is_probe) AS "reviews!""#,
        now,
        owner_id
    )
    .fetch_one(pool)
    .await?;

    let projects = sqlx::query_as!(
        ProjectStats,
        r#"SELECT p.id AS project_id, p.name,
             (SELECT COUNT(*) FROM project_words pw
              WHERE pw.project_id = p.id AND pw.retired_at IS NULL) AS "words!",
             (SELECT COUNT(*) FROM project_words pw
              JOIN cards c ON c.user_id = p.owner_id AND c.word_id = pw.word_id
              WHERE pw.project_id = p.id AND pw.retired_at IS NULL) AS "trained!",
             (SELECT COUNT(*) FROM project_words pw
              WHERE pw.project_id = p.id AND pw.retired_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM cards c
                                WHERE c.user_id = p.owner_id AND c.word_id = pw.word_id)
             ) AS "unencountered!"
           FROM projects p WHERE p.owner_id = $1 ORDER BY p.name"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;

    // Twelve weeks of days, empty ones included so the calendar has no gaps.
    let daily = sqlx::query_as!(
        Day,
        r#"SELECT d::date AS "date!", COALESCE(r.n, 0) AS "reviews!"
           FROM generate_series(
                    date_trunc('day', $1::timestamptz) - interval '83 days',
                    date_trunc('day', $1::timestamptz),
                    interval '1 day') AS d
           LEFT JOIN (
                SELECT date_trunc('day', r.reviewed_at) AS day, COUNT(*) AS n
                FROM reviews r
                JOIN projects p ON p.id = r.project_id
                WHERE p.owner_id = $2 AND NOT r.is_probe
                GROUP BY 1) r ON r.day = d
           ORDER BY d"#,
        now,
        owner_id
    )
    .fetch_all(pool)
    .await?;

    let streak = streak(&daily, now.date_naive());
    Ok(Statistics {
        totals,
        projects,
        daily,
        streak,
    })
}

/// The current and longest runs of consecutive days with at least one review.
/// A streak whose last review was yesterday still counts: today is not over.
fn streak(daily: &[Day], today: chrono::NaiveDate) -> Streak {
    let mut longest = 0i64;
    let mut run = 0i64;
    for day in daily {
        if day.reviews > 0 {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }

    let mut current = 0i64;
    let mut cursor = today;
    if daily.last().map(|day| day.reviews).unwrap_or(0) == 0 {
        // Today may simply not have started yet.
        cursor = today.pred_opt().unwrap_or(today);
        if daily
            .iter()
            .find(|day| day.date == cursor)
            .map(|day| day.reviews)
            .unwrap_or(0)
            == 0
        {
            return Streak {
                current: 0,
                longest,
            };
        }
    }
    while let Some(day) = daily.iter().find(|day| day.date == cursor) {
        if day.reviews == 0 {
            break;
        }
        current += 1;
        cursor = match cursor.pred_opt() {
            Some(previous) => previous,
            None => break,
        };
    }
    Streak { current, longest }
}
