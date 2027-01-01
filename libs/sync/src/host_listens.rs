//! The host's listening history in its `Library.db`: reading the feed,
//! merging what devices send, and the counters kept from it.
//!
//! Like [`host_db`](crate::host_db), this works on a connection the caller
//! opened. [`merge_listens`] and the functions after it write, so they need
//! the connection that owns the library.

use crate::host_db::HostDbError;
use crate::ids::LibraryId;
use crate::listens::{
    ListenDevice, ListenRecord, ListenUpload, ListensPage, ListensQuery, NewListen,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use spiral_listening::{format_time_ms, parse_time_ms, play_stats, Listen};
use std::collections::BTreeSet;

/// The first desktop schema with the feed.
pub const MIN_LISTENS_SCHEMA_VERSION: i64 = 13;

/// The listens in one [`ListensPage`].
pub const PAGE_LISTENS: usize = 1000;

/// The longest text kept in a listen's `completion`.
const MAX_COMPLETION_BYTES: usize = 64;

type Result<T> = std::result::Result<T, HostDbError>;

/// The page after `query`, from one consistent read. `recording` is the
/// host's setting, which isn't in the database.
pub fn read_listens_page(
    conn: &Connection,
    query: &ListensQuery,
    recording: bool,
    page_listens: usize,
) -> Result<ListensPage> {
    let tx = conn.unchecked_transaction()?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < MIN_LISTENS_SCHEMA_VERSION {
        return Err(HostDbError::UnsupportedSchema { version });
    }
    let (library_id, epoch, last_seq): (String, String, u64) = tx.query_row(
        "SELECT library_id, listen_epoch, listen_seq FROM library_meta",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let reset =
        query.epoch.as_ref() != Some(&epoch) || query.after > last_seq || !holds_last(&tx, query)?;
    let after = if reset { 0 } else { query.after };
    // One more than a page, to know whether another follows.
    let mut listens: Vec<(u64, ListenRecord)> = tx
        .prepare(
            "SELECT seq, id, track_id, started_at, ended_at, listened_seconds,
                    track_duration_seconds, completion, device_id, profile_id
             FROM listen_events WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?
        .query_map(params![after, page_listens + 1], |row| {
            Ok((
                row.get(0)?,
                ListenRecord {
                    id: row.get(1)?,
                    track_id: row.get(2)?,
                    started_at: row.get(3)?,
                    ended_at: row.get(4)?,
                    listened_seconds: row.get(5)?,
                    track_duration_seconds: row.get(6)?,
                    completion: row.get(7)?,
                    device_id: row.get(8)?,
                    profile_id: row.get(9)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let more = listens.len() > page_listens;
    listens.truncate(page_listens);
    let seq = match listens.last() {
        Some((seq, _)) if more => *seq,
        _ => last_seq,
    };
    let devices = tx
        .prepare("SELECT id, kind, name FROM listen_devices ORDER BY id")?
        .query_map([], |row| {
            Ok(ListenDevice {
                id: row.get(0)?,
                kind: row.get(1)?,
                name: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ListensPage {
        library_id: LibraryId::new(library_id),
        epoch,
        reset,
        seq,
        more,
        recording,
        listens: listens.into_iter().map(|(_, listen)| listen).collect(),
        devices,
    })
}

/// Whether the last listen the client was sent is still where it was. Also
/// `false` when it has gone with its track or moved to another since: then the
/// client reads everything once more, which does no harm.
fn holds_last(conn: &Connection, query: &ListensQuery) -> rusqlite::Result<bool> {
    let Some(last) = &query.last else {
        return Ok(true);
    };
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM listen_events WHERE id = ?1 AND seq <= ?2)",
        params![last, query.after],
        |row| row.get(0),
    )
}

/// A device recording listens, as the host knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListeningDevice {
    /// Names the device for good: the same after it is unpaired and paired
    /// again. Stays on the host.
    pub install_id: String,
    /// See [`ListenDevice::kind`].
    pub kind: String,
    pub name: String,
}

/// What [`merge_listens`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merged {
    /// The listens are another library's. Nothing was stored.
    WrongLibrary,
    /// The tracks that gained listens, each once. Empty when all of them were
    /// known or unusable.
    Tracks(Vec<String>),
}

/// Adds a device's listens to the history and brings the counters of their
/// tracks up to date, all in one transaction. Merging an upload again, whole
/// or in part, changes nothing.
///
/// A listen of a track since merged into another goes to the one kept. A
/// listen is skipped when its id is known, its track isn't in the library, or
/// its values make no sense. An end after `now_ms` (a clock that runs
/// ahead) counts as now.
pub fn merge_listens(
    conn: &Connection,
    device: &ListeningDevice,
    upload: &ListenUpload,
    now_ms: i64,
) -> Result<Merged> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let (library_id, profile_id): (String, String) = tx.query_row(
        "SELECT library_id, default_profile_id FROM library_meta",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if library_id != upload.library_id.as_str() {
        return Ok(Merged::WrongLibrary);
    }
    let mut device_id = None;
    let mut tracks = BTreeSet::new();
    for listen in &upload.listens {
        let Some(times) = usable(listen, now_ms) else {
            continue;
        };
        let track_id: Option<String> = tx
            .prepare_cached(
                "SELECT id FROM tracks
                 WHERE id = COALESCE((SELECT track_id FROM merged_tracks WHERE old_id = ?1), ?1)
                    AND NOT EXISTS (SELECT 1 FROM listen_events WHERE id = ?2)",
            )?
            .query_row([&listen.track_id, &listen.id], |row| row.get(0))
            .optional()?;
        let Some(track_id) = track_id else {
            continue;
        };
        let device_id = match &device_id {
            Some(id) => id,
            None => device_id.insert(upsert_device(&tx, device)?),
        };
        tx.prepare_cached(
            "INSERT INTO listen_events (
                id, track_id, started_at, ended_at, listened_seconds, library_listened_seconds,
                track_duration_seconds, completion, source, ui_mode, device_id, profile_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 'library', 'library', ?8, ?9)",
        )?
        .execute(params![
            listen.id,
            track_id,
            times.started_at,
            times.ended_at,
            listen.listened_seconds,
            listen
                .track_duration_seconds
                .filter(|d| d.is_finite() && *d > 0.0),
            listen.completion,
            device_id,
            profile_id,
        ])?;
        tracks.insert(track_id);
    }
    for track in &tracks {
        refresh_counters(&tx, track)?;
    }
    tx.commit()?;
    Ok(Merged::Tracks(tracks.into_iter().collect()))
}

struct Times {
    started_at: String,
    ended_at: String,
}

/// A listen's times as they are stored, or `None` for one that can't be.
fn usable(listen: &NewListen, now_ms: i64) -> Option<Times> {
    // Only the usual spelling, so one listen can't come in under two ids.
    let id = uuid::Uuid::parse_str(&listen.id).ok()?;
    if id.to_string() != listen.id
        || !listen.listened_seconds.is_finite()
        || listen.listened_seconds < 0.0
        || listen.completion.is_empty()
        || listen.completion.len() > MAX_COMPLETION_BYTES
    {
        return None;
    }
    let ended = parse_time_ms(&listen.ended_at)?.min(now_ms);
    let started = parse_time_ms(&listen.started_at)?.min(ended);
    Some(Times {
        started_at: format_time_ms(started)?,
        ended_at: format_time_ms(ended)?,
    })
}

/// The history's id for a device, added or brought up to date by its
/// `install_id`.
pub fn upsert_device(conn: &Connection, device: &ListeningDevice) -> rusqlite::Result<String> {
    let known: Option<(String, String, String)> = conn
        .query_row(
            "SELECT id, kind, name FROM listen_devices WHERE install_id = ?1",
            [&device.install_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((id, kind, name)) = known {
        if (&kind, &name) != (&device.kind, &device.name) {
            conn.execute(
                "UPDATE listen_devices SET kind = ?1, name = ?2 WHERE id = ?3",
                params![device.kind, device.name, id],
            )?;
        }
        return Ok(id);
    }
    let id = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO listen_devices (id, kind, name, install_id) VALUES (?1, ?2, ?3, ?4)",
        params![id, device.kind, device.name, device.install_id],
    )?;
    Ok(id)
}

/// The stored listens whose end time can be read, of one track or of all.
pub fn read_listens(conn: &Connection, track_id: Option<&str>) -> rusqlite::Result<Vec<Listen>> {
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
            .filter_map(rusqlite::Result::transpose)
            .collect(),
        None => conn
            .prepare(SELECT)?
            .query_map([], read)?
            .filter_map(rusqlite::Result::transpose)
            .collect(),
    }
}

/// Recomputes a track's play count and last played from its listens.
pub fn refresh_counters(conn: &Connection, track_id: &str) -> rusqlite::Result<()> {
    let stats = play_stats(&read_listens(conn, Some(track_id))?).remove(track_id);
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
