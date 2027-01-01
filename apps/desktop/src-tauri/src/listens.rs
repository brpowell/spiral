//! The listening history: one row in `listen_events` per close of a track, and the devices that
//! recorded them.
//!
//! The events are the truth. `tracks.play_count` and `last_played_at` are caches of them, always
//! recomputed from a track's events ([`refresh_counters`]) and never stepped, so events that arrive
//! late, in any order or from another device give the same numbers as if they came in turn.
//!
//! Every event has a `seq`, its place in the feed other devices read. Triggers hand it out when an
//! event is inserted or moves to another track, so no write path can forget to.

use crate::ids::{EventId, TrackId};
use crate::models::{ClearListenHistoryResult, ListenEventInput, RecordListenEventResult};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use spiral_listening::{format_time_ms, parse_time_ms, play_stats, Listen};
use std::fs;
use std::io;
use std::path::Path;

/// `listen_devices.kind` of a computer running this app.
const KIND_COMPUTER: &str = "computer";

const MACHINE_ID_FILE: &str = "listen-device-id";

/// The computer this app runs on, as the history names it.
#[derive(Debug, Clone)]
pub struct ThisComputer {
    /// Made on first launch and kept in app data, not in the library: a library moved or copied to
    /// another computer must not take it along.
    install_id: String,
    name: String,
}

impl ThisComputer {
    /// The id kept in `app_data`, made if there is none yet.
    pub fn load(app_data: &Path, name: String) -> io::Result<Self> {
        let path = app_data.join(MACHINE_ID_FILE);
        let saved = match fs::read_to_string(&path) {
            Ok(text) => uuid::Uuid::parse_str(text.trim()).ok(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            // Unreadable for now. Replacing it would make this computer a second device.
            Err(err) => return Err(err),
        };
        let install_id = match saved {
            Some(id) => id.to_string(),
            None => {
                let id = uuid::Uuid::now_v7().to_string();
                fs::create_dir_all(app_data)?;
                fs::write(&path, &id)?;
                id
            }
        };
        Ok(Self { install_id, name })
    }
}

/// The library's device row for this computer, added on first use. The entry the upgrade made for
/// plays recorded before devices had names goes to the first computer that asks.
fn computer_device(conn: &Connection, computer: &ThisComputer) -> rusqlite::Result<String> {
    let known: Option<(String, String)> = conn
        .query_row(
            "SELECT id, name FROM listen_devices WHERE install_id = ?1",
            [&computer.install_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, name)) = known {
        if name != computer.name {
            conn.execute(
                "UPDATE listen_devices SET name = ?1 WHERE id = ?2",
                params![computer.name, id],
            )?;
        }
        return Ok(id);
    }
    let unclaimed: Option<String> = conn
        .query_row(
            "SELECT id FROM listen_devices WHERE kind = ?1 AND install_id IS NULL",
            [KIND_COMPUTER],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = unclaimed {
        conn.execute(
            "UPDATE listen_devices SET install_id = ?1, name = ?2 WHERE id = ?3",
            params![computer.install_id, computer.name, id],
        )?;
        return Ok(id);
    }
    let id = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO listen_devices (id, kind, name, install_id) VALUES (?1, ?2, ?3, ?4)",
        params![id, KIND_COMPUTER, computer.name, computer.install_id],
    )?;
    Ok(id)
}

/// The stored listens whose end time can be read, of one track or of all.
pub fn read_listens(
    conn: &Connection,
    track_id: Option<&TrackId>,
) -> rusqlite::Result<Vec<Listen>> {
    const SELECT: &str = "SELECT id, track_id, ended_at, listened_seconds,
                                 track_duration_seconds, completion
                          FROM listen_events";
    let read = |row: &rusqlite::Row| {
        let ended_at: String = row.get(2)?;
        let Some(ended_at_ms) = parse_time_ms(&ended_at) else {
            return Ok(None);
        };
        Ok(Some(Listen {
            id: row.get(0)?,
            track_id: row.get(1)?,
            ended_at_ms,
            listened_seconds: row.get(3)?,
            track_duration_seconds: row.get(4)?,
            completion: row.get(5)?,
        }))
    };
    match track_id {
        Some(id) => conn
            .prepare_cached(&format!("{SELECT} WHERE track_id = ?1"))?
            .query_map([id], read)?
            .filter_map(Result::transpose)
            .collect(),
        None => conn
            .prepare(SELECT)?
            .query_map([], read)?
            .filter_map(Result::transpose)
            .collect(),
    }
}

/// Recompute a track's play count and last played from its events.
pub fn refresh_counters(conn: &Connection, track_id: &TrackId) -> rusqlite::Result<()> {
    let stats = play_stats(&read_listens(conn, Some(track_id))?).remove(track_id.as_str());
    conn.execute(
        "UPDATE tracks SET play_count = ?1, last_played_at = ?2 WHERE id = ?3",
        params![
            stats.as_ref().map_or(0, |s| s.play_count),
            stats
                .as_ref()
                .and_then(|s| format_time_ms(s.last_played_at_ms)),
            track_id
        ],
    )?;
    Ok(())
}

fn counters(conn: &Connection, track_id: &TrackId) -> rusqlite::Result<(u32, String)> {
    conn.query_row(
        "SELECT play_count, COALESCE(last_played_at, '') FROM tracks WHERE id = ?1",
        params![track_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

/// Return current counters without inserting (recording disabled).
pub fn skip_recording(
    conn: &Connection,
    track_id: &TrackId,
) -> rusqlite::Result<RecordListenEventResult> {
    let (play_count, last_played_at) = counters(conn, track_id)?;
    Ok(RecordListenEventResult {
        event_id: EventId::default(),
        play_count,
        last_played_at,
        counted: false,
        recorded: false,
    })
}

/// Insert a listen on this computer. One that counts as a play (`spiral_listening::qualifies`)
/// shows in the track's counters; short skips are still stored but leave them alone. Without
/// `computer` (its id couldn't be read or saved) the listen is kept with no device.
pub fn record(
    conn: &mut Connection,
    event: &ListenEventInput,
    computer: Option<&ThisComputer>,
) -> rusqlite::Result<RecordListenEventResult> {
    let tx = conn.transaction()?;
    let event_id = EventId::new();
    let device_id = computer.map(|c| computer_device(&tx, c)).transpose()?;

    tx.execute(
        "INSERT INTO listen_events (
            id, track_id, started_at, ended_at, listened_seconds,
            library_listened_seconds, skin_listened_seconds,
            track_duration_seconds, completion, source, ui_mode,
            theme_id, theme_name, skin_id, skin_name, visualizer_id, visualizer_name,
            device_id, profile_id
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                  ?18, (SELECT default_profile_id FROM library_meta))",
        params![
            event_id,
            event.track_id,
            event.started_at,
            event.ended_at,
            event.listened_seconds,
            event.library_listened_seconds,
            event.skin_listened_seconds,
            event.track_duration_seconds,
            event.completion,
            event.source,
            event.ui_mode,
            event.theme_id,
            event.theme_name,
            event.skin_id,
            event.skin_name,
            event.visualizer_id,
            event.visualizer_name,
            device_id,
        ],
    )?;
    refresh_counters(&tx, &event.track_id)?;
    let (play_count, last_played_at) = counters(&tx, &event.track_id)?;
    tx.commit()?;

    Ok(RecordListenEventResult {
        event_id,
        play_count,
        last_played_at,
        counted: spiral_listening::qualifies(
            &event.completion,
            event.listened_seconds,
            event.track_duration_seconds,
        ),
        recorded: true,
    })
}

/// Clear listen history: every event, or with `within_hours` those that ended in the last that many
/// hours (browser-style "clear recent"). Play counts follow the events that are left.
///
/// A clear starts a new `listen_epoch`, which tells other devices to drop their copy and read the
/// history again.
pub fn clear(
    conn: &Connection,
    within_hours: Option<u32>,
) -> rusqlite::Result<ClearListenHistoryResult> {
    // Before any date there is, when the range reaches that far back.
    let cutoff = within_hours.map(|hours| {
        format_time_ms(Utc::now().timestamp_millis() - i64::from(hours) * 3_600_000)
            .unwrap_or_default()
    });
    let tx = conn.unchecked_transaction()?;
    let deleted = match &cutoff {
        Some(cutoff) => {
            let tracks: Vec<TrackId> = tx
                .prepare("SELECT DISTINCT track_id FROM listen_events WHERE ended_at >= ?1")?
                .query_map([cutoff], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let deleted = tx.execute("DELETE FROM listen_events WHERE ended_at >= ?1", [cutoff])?;
            for track in &tracks {
                refresh_counters(&tx, track)?;
            }
            deleted
        }
        None => {
            let deleted = tx.execute("DELETE FROM listen_events", [])?;
            tx.execute(
                "UPDATE tracks SET play_count = 0, last_played_at = NULL",
                [],
            )?;
            deleted
        }
    };
    tx.execute(
        "UPDATE library_meta SET listen_epoch = ?1",
        [uuid::Uuid::now_v7().to_string()],
    )?;
    tx.commit()?;

    Ok(ClearListenHistoryResult {
        deleted_events: deleted as u64,
        reset_counters: within_hours.is_none() || deleted > 0,
    })
}

/// Give a track `n` plays, as events.
#[cfg(test)]
pub fn add_test_plays(conn: &Connection, track_id: &TrackId, n: u32) {
    for i in 0..n {
        conn.execute(
            "INSERT INTO listen_events (id, track_id, started_at, ended_at, listened_seconds,
                                        completion)
             VALUES (?1, ?2, '2026-07-13T12:00:00.000Z', ?3, 180.0, 'natural_end')",
            params![
                EventId::new(),
                track_id,
                format!("2026-07-13T12:{:02}:00.000Z", i + 3)
            ],
        )
        .unwrap();
    }
    refresh_counters(conn, track_id).unwrap();
}

#[cfg(test)]
mod tests;
