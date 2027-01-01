//! The listening history on the device: the host's, as last read, and the
//! listens recorded here that the host doesn't have yet.
//!
//! There is no networking here. The app:
//!
//! 1. Records a listen when a track closes ([`Replica::record_listen`]), and
//!    while one plays now and then saves how far it got
//!    ([`Replica::checkpoint_listen`]), so a killed app loses little. At
//!    launch, [`Replica::recover_open_listen`] records what was left open.
//! 2. Sends [`Replica::pending_listens`] with `POST /v1/listens` until there
//!    are none, handing each answer to [`Replica::listens_uploaded`]. An
//!    upload whose answer was lost is sent again; the host keeps one of each.
//! 3. Then reads `GET /v1/listens` from [`Replica::listens_query`], handing
//!    each page to [`Replica::apply_listens_page`] until there are no more.
//!    Fetch the catalog first, as its apply drops listens of tracks that are
//!    gone.
//!
//! Play counts and scores are worked out from both kinds of listen on every
//! read ([`Replica::play_stats`], [`Replica::popularity`]), with the rules the
//! host uses. Nothing counted is stored or sent.
//!
//! # Unsent listens
//!
//! They live in a file of their own, attached as `unsent`, because they must
//! outlive this replica: pairing again starts a new one. Each is marked with
//! its library and only ever goes back to that one. Until the app names a
//! file ([`Replica::open_with_unsent`]) they are kept in memory. A damaged
//! file is moved aside (`.damaged`) and a new one started: it must not keep
//! the library from opening, and pairing again wouldn't replace it.
//!
//! # Starting over
//!
//! When the host says to (`reset`: it cleared its history, or was restored),
//! the listens held are kept on show until the last page is in, and then
//! those that didn't come again go. A reload cut off halfway never shows half
//! a history.

use super::{read_cursor, Replica, ReplicaError, Result};
use crate::listens::{
    ListenDevice, ListenRecord, ListenUpload, ListenUploadResponse, ListensPage, ListensQuery,
    NewListen,
};
use rusqlite::{
    params, Connection, ErrorCode, OptionalExtension, Row, Transaction, TransactionBehavior,
};
use spiral_listening::{
    format_time_ms, parse_time_ms, play_stats, popularity, Listen, PlayStats, PopularityParams,
};
use std::collections::HashMap;
use std::path::Path;

/// The listens in one upload. Below the host's limit, so a slow connection
/// gets somewhere.
const UPLOAD_LISTENS: usize = 200;

/// `unsent`'s own migrations, append-only like the replica's.
const UNSENT_MIGRATIONS: &[&str] = &[
    // 1: listens waiting to be sent, and the one playing now.
    "CREATE TABLE unsent.listens (
         seq INTEGER PRIMARY KEY AUTOINCREMENT,
         id TEXT NOT NULL UNIQUE,
         library_id TEXT NOT NULL,
         track_id TEXT NOT NULL,
         started_at TEXT NOT NULL,
         ended_at TEXT NOT NULL,
         listened_seconds REAL NOT NULL,
         track_duration_seconds REAL,
         completion TEXT NOT NULL
     );
     CREATE TABLE unsent.open_listen (
         id INTEGER PRIMARY KEY CHECK (id = 1),
         library_id TEXT NOT NULL,
         track_id TEXT NOT NULL,
         started_at TEXT NOT NULL,
         ended_at TEXT NOT NULL,
         listened_seconds REAL NOT NULL,
         track_duration_seconds REAL
     );",
];

/// Attaches the file unsent listens are kept in, or memory without one.
pub(super) fn attach_unsent(conn: &mut Connection, path: Option<&Path>) -> Result<()> {
    match (try_attach_unsent(conn, path), path) {
        (Err(ReplicaError::Sqlite(e)), Some(path)) if is_damage(&e) => {
            // Not attached when it isn't a database at all. Any other failure
            // shows when the new one is attached.
            let _ = conn.execute("DETACH DATABASE unsent", []);
            move_aside(path)?;
            try_attach_unsent(conn, Some(path))
        }
        (result, _) => result,
    }
}

fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
    )
}

/// Renames a database and what SQLite keeps beside it, replacing an earlier
/// one that was moved.
fn move_aside(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", ""] {
        let beside = |tail: &str| {
            let mut name = path.as_os_str().to_owned();
            name.push(tail);
            name
        };
        match std::fs::rename(beside(suffix), beside(&format!(".damaged{suffix}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)).into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn try_attach_unsent(conn: &mut Connection, path: Option<&Path>) -> Result<()> {
    match path {
        Some(path) => {
            conn.execute("ATTACH DATABASE ?1 AS unsent", [path.to_string_lossy()])?;
            let mode: String =
                conn.query_row("PRAGMA unsent.journal_mode = WAL", [], |row| row.get(0))?;
            if !mode.eq_ignore_ascii_case("wal") {
                return Err(ReplicaError::NotWal { mode });
            }
            // Nothing else has these listens, so they must survive power loss.
            conn.execute_batch("PRAGMA unsent.synchronous = FULL;")?;
            // Small, so this is quick. Damage found later would stop every write.
            let check: String =
                conn.query_row("PRAGMA unsent.quick_check(1)", [], |row| row.get(0))?;
            if check != "ok" {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                    Some(check),
                )
                .into());
            }
        }
        None => {
            conn.execute("ATTACH DATABASE ':memory:' AS unsent", [])?;
        }
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA unsent.user_version", [], |row| row.get(0))?;
    let applied = usize::try_from(version)
        .ok()
        .filter(|&v| v <= UNSENT_MIGRATIONS.len())
        .ok_or(ReplicaError::UnsupportedSchema { version })?;
    for (done, sql) in UNSENT_MIGRATIONS.iter().enumerate().skip(applied) {
        tx.execute_batch(sql)?;
        tx.execute_batch(&format!("PRAGMA unsent.user_version = {};", done + 1))?;
    }
    tx.commit()?;
    Ok(())
}

/// A listen on this device, as the player saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalListen {
    pub track_id: String,
    /// Unix milliseconds.
    pub started_at_ms: i64,
    /// Unix milliseconds. For a listen still open, now.
    pub ended_at_ms: i64,
    /// Time the track was heard: pauses and waits for data don't count.
    pub listened_seconds: f64,
    pub track_duration_seconds: Option<f64>,
}

/// Listens to send as `POST /v1/listens`.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingListens {
    /// The request body. Hand it back with the answer.
    pub upload: ListenUpload,
    /// There are more to send after these.
    pub more: bool,
}

/// What [`Replica::apply_listens_page`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListensOutcome {
    /// The page is stored.
    Applied {
        /// Play counts or scores may differ now.
        changed: bool,
        /// Fetch [`Replica::listens_query`] again.
        more: bool,
        /// Whether listens are recorded from here on.
        recording: bool,
    },
    /// The page is another library's: the host has switched. Nothing was
    /// stored. Sync the catalog first.
    OtherLibrary,
}

impl Replica {
    /// Keeps a finished listen, to be sent. `false` when it isn't kept: the
    /// host records no history, or the replica has no library yet.
    pub fn record_listen(&mut self, listen: &LocalListen, completion: &str) -> Result<bool> {
        let tx = self.immediate()?;
        tx.execute("DELETE FROM unsent.open_listen", [])?;
        let kept = keep_listen(&tx, listen, completion)?;
        tx.commit()?;
        Ok(kept)
    }

    /// Saves how far the open listen got, replacing what was saved before.
    /// Call it on a pause and every half minute of playing. Recording the
    /// listen removes it.
    pub fn checkpoint_listen(&mut self, listen: &LocalListen) -> Result<()> {
        let tx = self.immediate()?;
        tx.execute("DELETE FROM unsent.open_listen", [])?;
        if let (Some(library), Some(l)) = (recording_library(&tx)?, stored(listen)) {
            tx.execute(
                "INSERT INTO unsent.open_listen (id, library_id, track_id, started_at, ended_at,
                     listened_seconds, track_duration_seconds)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    library,
                    l.track_id,
                    l.started_at,
                    l.ended_at,
                    l.listened_seconds,
                    l.track_duration_seconds
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Keeps the listen an earlier run of the app left open, as
    /// `interrupted`. Call it once at launch, before playing.
    pub fn recover_open_listen(&mut self) -> Result<bool> {
        let tx = self.immediate()?;
        let found = tx.execute(
            "INSERT INTO unsent.listens (id, library_id, track_id, started_at, ended_at,
                 listened_seconds, track_duration_seconds, completion)
             SELECT ?1, library_id, track_id, started_at, ended_at, listened_seconds,
                 track_duration_seconds, 'interrupted'
             FROM unsent.open_listen",
            [new_id()],
        )?;
        tx.execute("DELETE FROM unsent.open_listen", [])?;
        tx.commit()?;
        Ok(found > 0)
    }

    /// The oldest unsent listens of this replica's library; `None` when the
    /// host has them all.
    pub fn pending_listens(&self) -> Result<Option<PendingListens>> {
        let Some(cursor) = read_cursor(&self.conn)? else {
            return Ok(None);
        };
        let mut listens: Vec<NewListen> = self
            .conn
            .prepare_cached(
                "SELECT id, track_id, started_at, ended_at, listened_seconds,
                     track_duration_seconds, completion
                 FROM unsent.listens WHERE library_id = ?1 ORDER BY seq LIMIT ?2",
            )?
            .query_map(
                params![cursor.library_id.as_str(), UPLOAD_LISTENS + 1],
                |row| {
                    Ok(NewListen {
                        id: row.get(0)?,
                        track_id: row.get(1)?,
                        started_at: row.get(2)?,
                        ended_at: row.get(3)?,
                        listened_seconds: row.get(4)?,
                        track_duration_seconds: row.get(5)?,
                        completion: row.get(6)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?;
        if listens.is_empty() {
            return Ok(None);
        }
        let more = listens.len() > UPLOAD_LISTENS;
        listens.truncate(UPLOAD_LISTENS);
        Ok(Some(PendingListens {
            upload: ListenUpload {
                library_id: cursor.library_id,
                listens,
            },
            more,
        }))
    }

    /// Takes the host's answer to an upload: its listens are no longer
    /// unsent. They stay on show until the history is next read, which brings
    /// those the host kept.
    pub fn listens_uploaded(
        &mut self,
        sent: &ListenUpload,
        response: &ListenUploadResponse,
    ) -> Result<()> {
        let tx = self.immediate()?;
        let ours = read_cursor(&tx)?.is_some_and(|cursor| cursor.library_id == sent.library_id);
        for listen in &sent.listens {
            if ours && response.recording {
                tx.prepare_cached(
                    "INSERT INTO listen_events (id, track_id, started_at, ended_at,
                         listened_seconds, track_duration_seconds, completion, unconfirmed)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)
                     ON CONFLICT (id) DO NOTHING",
                )?
                .execute(params![
                    listen.id,
                    listen.track_id,
                    listen.started_at,
                    listen.ended_at,
                    listen.listened_seconds,
                    listen.track_duration_seconds,
                    listen.completion
                ])?;
            }
            tx.prepare_cached("DELETE FROM unsent.listens WHERE id = ?1")?
                .execute([&listen.id])?;
        }
        if ours {
            set_recording(&tx, response.recording)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// [`Replica::listens_uploaded`] for the JSON bodies.
    pub fn listens_uploaded_json(&mut self, sent: &[u8], response: &[u8]) -> Result<()> {
        self.listens_uploaded(
            &serde_json::from_slice(sent)?,
            &serde_json::from_slice(response)?,
        )
    }

    /// Where to read the host's history on from.
    pub fn listens_query(&self) -> Result<ListensQuery> {
        Ok(self
            .conn
            .query_row("SELECT epoch, seq, last_id FROM listen_state", [], |row| {
                Ok(ListensQuery {
                    epoch: row.get(0)?,
                    after: row.get(1)?,
                    last: row.get(2)?,
                })
            })?)
    }

    /// Stores a page of the host's history and the place to read on from, in
    /// one transaction.
    pub fn apply_listens_page(&mut self, page: &ListensPage) -> Result<ListensOutcome> {
        let tx = self.immediate()?;
        if read_cursor(&tx)?.is_none_or(|cursor| cursor.library_id != page.library_id) {
            return Ok(ListensOutcome::OtherLibrary);
        }
        let mut changed = !page.listens.is_empty();
        if page.reset {
            tx.execute("UPDATE listen_events SET unconfirmed = 1", [])?;
        }
        for listen in &page.listens {
            tx.prepare_cached(
                "INSERT INTO listen_events (id, track_id, started_at, ended_at,
                     listened_seconds, track_duration_seconds, completion, device_id, profile_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (id) DO UPDATE SET
                     track_id = excluded.track_id,
                     started_at = excluded.started_at,
                     ended_at = excluded.ended_at,
                     listened_seconds = excluded.listened_seconds,
                     track_duration_seconds = excluded.track_duration_seconds,
                     completion = excluded.completion,
                     device_id = excluded.device_id,
                     profile_id = excluded.profile_id,
                     unconfirmed = 0",
            )?
            .execute(params![
                listen.id,
                listen.track_id,
                listen.started_at,
                listen.ended_at,
                listen.listened_seconds,
                listen.track_duration_seconds,
                listen.completion,
                listen.device_id,
                listen.profile_id
            ])?;
            // One of ours whose upload was answered to nobody.
            tx.prepare_cached("DELETE FROM unsent.listens WHERE id = ?1")?
                .execute([&listen.id])?;
        }
        if !page.more {
            changed |= tx.execute("DELETE FROM listen_events WHERE unconfirmed = 1", [])? > 0;
        }
        tx.execute("DELETE FROM listen_devices", [])?;
        for device in &page.devices {
            tx.prepare_cached("INSERT INTO listen_devices (id, kind, name) VALUES (?1, ?2, ?3)")?
                .execute([&device.id, &device.kind, &device.name])?;
        }
        tx.execute(
            "UPDATE listen_state SET epoch = ?1, seq = ?2,
                 last_id = COALESCE(?3, CASE WHEN ?4 THEN NULL ELSE last_id END)",
            params![
                page.epoch,
                page.seq,
                page.listens.last().map(|l| &l.id),
                page.reset
            ],
        )?;
        changed |= set_recording(&tx, page.recording)?;
        tx.commit()?;
        Ok(ListensOutcome::Applied {
            changed,
            more: page.more,
            recording: page.recording,
        })
    }

    /// [`Replica::apply_listens_page`] for the JSON body of `GET /v1/listens`.
    pub fn apply_listens_page_json(&mut self, json: &[u8]) -> Result<ListensOutcome> {
        let page: ListensPage = serde_json::from_slice(json)?;
        self.apply_listens_page(&page)
    }

    /// Every listen known here, the host's and the unsent, by id. An unsent
    /// one has no device yet.
    pub fn listens(&self) -> Result<Vec<ListenRecord>> {
        self.read_history(|row| {
            Ok(ListenRecord {
                id: row.get(0)?,
                track_id: row.get(1)?,
                started_at: row.get(2)?,
                ended_at: row.get(3)?,
                listened_seconds: row.get(4)?,
                track_duration_seconds: row.get(5)?,
                completion: row.get(6)?,
                device_id: row.get(7)?,
                profile_id: row.get(8)?,
            })
        })
    }

    /// Every device in the host's history.
    pub fn listen_devices(&self) -> Result<Vec<ListenDevice>> {
        Ok(self
            .conn
            .prepare("SELECT id, kind, name FROM listen_devices ORDER BY id")?
            .query_map([], |row| {
                Ok(ListenDevice {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    name: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Play count and last played of every track that has been played.
    pub fn play_stats(&self) -> Result<HashMap<String, PlayStats>> {
        Ok(play_stats(&self.scored_listens()?))
    }

    /// Popularity at `now_ms`, as the host scores it: every track with a
    /// score above 0.
    pub fn popularity(
        &self,
        now_ms: i64,
        params: &PopularityParams,
    ) -> Result<HashMap<String, f64>> {
        let mut scores = popularity(self.scored_listens()?, now_ms, params);
        scores.retain(|_, score| *score > 0.0);
        Ok(scores)
    }

    fn scored_listens(&self) -> Result<Vec<Listen>> {
        let listens = self.read_history(|row| {
            let ended_at: String = row.get(3)?;
            Ok(match parse_time_ms(&ended_at) {
                Some(ended_at_ms) => Some(Listen {
                    id: row.get(0)?,
                    track_id: row.get(1)?,
                    ended_at_ms,
                    listened_seconds: row.get(4)?,
                    track_duration_seconds: row.get(5)?,
                    completion: row.get(6)?,
                }),
                None => None,
            })
        })?;
        Ok(listens.into_iter().flatten().collect())
    }

    /// Both kinds of listen, each once: one that is sent and read back while
    /// it still waits here counts as the host's.
    fn read_history<T>(&self, map: impl Fn(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT id, track_id, started_at, ended_at, listened_seconds,
                     track_duration_seconds, completion, device_id, profile_id
                 FROM listen_events
                 UNION ALL
                 SELECT id, track_id, started_at, ended_at, listened_seconds,
                     track_duration_seconds, completion, NULL, NULL
                 FROM unsent.listens
                 WHERE library_id = (SELECT library_id FROM sync_cursor)
                   AND id NOT IN (SELECT id FROM listen_events)
                 ORDER BY id",
            )?
            .query_map([], |row| map(row))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn immediate(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

/// Before a snapshot replaces the catalog. The host may be another library,
/// or a restored one whose feed went back, so its history is read again from
/// the start; another library's listens go now.
pub(super) fn before_snapshot(tx: &Transaction, library_id: &str) -> Result<()> {
    let same = read_cursor(tx)?.is_none_or(|cursor| cursor.library_id.as_str() == library_id);
    if !same {
        tx.execute_batch(
            "DELETE FROM listen_events; DELETE FROM listen_devices;
             UPDATE listen_state SET recording = 1;",
        )?;
    }
    tx.execute(
        "UPDATE listen_state SET epoch = NULL, seq = 0, last_id = NULL",
        [],
    )?;
    Ok(())
}

/// After the catalog changed: a deleted track takes its listens along, as on
/// the host. The catalog is always newer than the listens held, so a track it
/// doesn't have is gone rather than yet to come.
pub(super) fn after_catalog(tx: &Transaction) -> Result<()> {
    tx.execute(
        "DELETE FROM listen_events WHERE track_id NOT IN (SELECT id FROM tracks)",
        [],
    )?;
    Ok(())
}

/// The library to record for, unless its host records no history.
fn recording_library(conn: &Connection) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT library_id FROM sync_cursor, listen_state WHERE recording = 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

/// Notes whether the host records history. When it doesn't, what waits for it
/// goes. Returns whether any listen did.
fn set_recording(tx: &Transaction, recording: bool) -> Result<bool> {
    tx.execute("UPDATE listen_state SET recording = ?1", [recording])?;
    if recording {
        return Ok(false);
    }
    const OURS: &str = "WHERE library_id = (SELECT library_id FROM sync_cursor)";
    tx.execute(&format!("DELETE FROM unsent.open_listen {OURS}"), [])?;
    Ok(tx.execute(&format!("DELETE FROM unsent.listens {OURS}"), [])? > 0)
}

struct Stored<'a> {
    track_id: &'a str,
    started_at: String,
    ended_at: String,
    listened_seconds: f64,
    track_duration_seconds: Option<f64>,
}

/// A listen as it is stored; `None` for one that makes no sense.
fn stored(listen: &LocalListen) -> Option<Stored<'_>> {
    (listen.listened_seconds.is_finite() && listen.listened_seconds >= 0.0).then_some(())?;
    Some(Stored {
        track_id: &listen.track_id,
        started_at: format_time_ms(listen.started_at_ms.min(listen.ended_at_ms))?,
        ended_at: format_time_ms(listen.ended_at_ms)?,
        listened_seconds: listen.listened_seconds,
        track_duration_seconds: listen
            .track_duration_seconds
            .filter(|d| d.is_finite() && *d > 0.0),
    })
}

fn keep_listen(tx: &Transaction, listen: &LocalListen, completion: &str) -> Result<bool> {
    let (Some(library), Some(l)) = (recording_library(tx)?, stored(listen)) else {
        return Ok(false);
    };
    tx.execute(
        "INSERT INTO unsent.listens (id, library_id, track_id, started_at, ended_at,
             listened_seconds, track_duration_seconds, completion)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            new_id(),
            library,
            l.track_id,
            l.started_at,
            l.ended_at,
            l.listened_seconds,
            l.track_duration_seconds,
            completion
        ],
    )?;
    Ok(true)
}

fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}
