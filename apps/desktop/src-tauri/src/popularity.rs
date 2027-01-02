//! Per-track popularity, computed on demand from `listen_events`.
//!
//! The rules live in `spiral-listening`, shared with the clients so every device scores alike; this
//! module reads the log. Nothing is stored, so any half-life works without a migration, and
//! clearing listen history is reflected immediately.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use spiral_listening::popularity;
use spiral_sync::host_listens::read_listens;

pub use spiral_listening::PopularityParams;

/// One track's score. Tracks with no positive score are omitted from results; treat absent as 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackPopularity {
    pub track_id: String,
    pub score: f64,
}

/// Score tracks from the stored listen history, highest first (ties by track id).
pub fn track_popularity(
    conn: &Connection,
    params: &PopularityParams,
    now: DateTime<Utc>,
) -> Result<Vec<TrackPopularity>, rusqlite::Error> {
    let scores = popularity(read_listens(conn, None)?, now.timestamp_millis(), params);
    let mut out: Vec<TrackPopularity> = scores
        .into_iter()
        .filter(|(_, score)| *score > 0.0)
        .map(|(track_id, score)| TrackPopularity { track_id, score })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.track_id.cmp(&b.track_id))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{EventId, TrackId};
    use rusqlite::params;

    /// A readable test id.
    fn tid(n: i64) -> TrackId {
        TrackId::from(n.to_string().as_str())
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-16T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn no_decay() -> PopularityParams {
        PopularityParams {
            half_life_days: None,
            repeat_falloff: 1.0,
            ..PopularityParams::default()
        }
    }

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        crate::db_migrations::run(&conn, None).unwrap();
        conn.execute(
            "INSERT INTO sources (name, root_path, created_at) VALUES ('Music', '/music', 'now')",
            [],
        )
        .unwrap();
        conn
    }

    fn insert_track(conn: &Connection, id: i64) {
        conn.execute(
            "INSERT INTO tracks (id, title, rel_path, date_added, source_id)
             VALUES (?1, 'T', ?2, '2026-01-01T00:00:00Z', 1)",
            params![tid(id), format!("{id}.mp3")],
        )
        .unwrap();
    }

    fn insert_event(conn: &Connection, track_id: i64, ended_at: &str, completion: &str) {
        conn.execute(
            "INSERT INTO listen_events
               (id, track_id, started_at, ended_at, listened_seconds, track_duration_seconds,
                completion)
             VALUES (?1, ?2, ?3, ?3, 200.0, 200.0, ?4)",
            params![EventId::new(), tid(track_id), ended_at, completion],
        )
        .unwrap();
    }

    #[test]
    fn track_popularity_reads_events_and_sorts_descending() {
        let conn = test_conn();
        insert_track(&conn, 1);
        insert_track(&conn, 2);
        insert_event(&conn, 1, "2026-11-10T12:00:00Z", "natural_end");
        insert_event(&conn, 2, "2026-11-01T12:00:00Z", "natural_end");
        insert_event(&conn, 2, "2026-11-02T12:00:00Z", "natural_end");
        insert_event(&conn, 2, "2026-11-03T12:00:00Z", "natural_end");

        let ranked = track_popularity(&conn, &no_decay(), now()).unwrap();
        assert_eq!(
            ranked
                .iter()
                .map(|t| t.track_id.clone())
                .collect::<Vec<_>>(),
            vec![tid(2).to_string(), tid(1).to_string()]
        );

        // A short half-life flips it: the single recent play beats three stale ones.
        let trending = PopularityParams {
            half_life_days: Some(3.0),
            ..no_decay()
        };
        let ranked = track_popularity(&conn, &trending, now()).unwrap();
        assert_eq!(ranked[0].track_id, tid(1).as_str());
    }

    #[test]
    fn track_popularity_skips_unparsable_timestamps() {
        let conn = test_conn();
        insert_track(&conn, 1);
        insert_event(&conn, 1, "not a date", "natural_end");
        assert!(track_popularity(&conn, &no_decay(), now())
            .unwrap()
            .is_empty());
    }
}
