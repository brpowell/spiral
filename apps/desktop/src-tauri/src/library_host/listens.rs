//! Listens from devices, merged into the library the app has open.

use crate::commands::library::DbState;
use crate::settings;
use rusqlite::Connection;
use serde::Serialize;
use spiral_host_api::{HostLibraryError, ListenLog};
use spiral_sync::host_listens::{merge_listens, ListeningDevice, Merged};
use spiral_sync::ListenUpload;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

/// Emitted with the new [`TrackCounters`] of every track that gained listens from a device.
pub const LISTENS_EVENT: &str = "library-host://listens";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackCounters {
    pub track_id: String,
    pub play_count: u32,
    pub last_played_at: Option<String>,
}

/// The running app's history: its setting, its database connection and its UI.
pub struct AppListenLog(pub AppHandle);

impl ListenLog for AppListenLog {
    fn recording(&self) -> bool {
        settings::listening_history_enabled(&self.0)
    }

    fn merge(
        &self,
        device: &ListeningDevice,
        upload: &ListenUpload,
    ) -> Result<Merged, HostLibraryError> {
        let db = self
            .0
            .try_state::<DbState>()
            .ok_or_else(|| HostLibraryError::storage("the library isn't open"))?;
        let (merged, counters) =
            merge(&db.0, device, upload, chrono::Utc::now().timestamp_millis())?;
        if !counters.is_empty() {
            let _ = self.0.emit(LISTENS_EVENT, counters);
        }
        Ok(merged)
    }
}

/// Merges an upload on the app's own connection and reads what changed for the UI.
fn merge(
    db: &Mutex<Connection>,
    device: &ListeningDevice,
    upload: &ListenUpload,
    now_ms: i64,
) -> Result<(Merged, Vec<TrackCounters>), HostLibraryError> {
    let conn = db
        .lock()
        .map_err(|e| HostLibraryError::storage(e.to_string()))?;
    let merged = merge_listens(&conn, device, upload, now_ms).map_err(HostLibraryError::storage)?;
    let Merged::Tracks(tracks) = &merged else {
        return Ok((merged, Vec::new()));
    };
    let counters = tracks
        .iter()
        .map(|id| {
            conn.query_row(
                "SELECT id, play_count, last_played_at FROM tracks WHERE id = ?1",
                [id],
                |row| {
                    Ok(TrackCounters {
                        track_id: row.get(0)?,
                        play_count: row.get(1)?,
                        last_played_at: row.get(2)?,
                    })
                },
            )
        })
        .collect::<Result<_, _>>()
        .map_err(HostLibraryError::storage)?;
    Ok((merged, counters))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_test_support::{add_user_source, conn, insert_track};
    use spiral_sync::{LibraryId, NewListen};
    use std::path::Path;

    #[test]
    fn a_phones_plays_reach_the_library_and_the_ui_once() {
        let conn = conn();
        let source = add_user_source(&conn, Path::new("/music"));
        let track = insert_track(&conn, "a.mp3", source).to_string();
        let library: String = conn
            .query_row("SELECT library_id FROM library_meta", [], |r| r.get(0))
            .unwrap();
        let db = Mutex::new(conn);
        let phone = ListeningDevice {
            install_id: "phone".into(),
            kind: "phone".into(),
            name: "iPhone".into(),
        };
        let upload = ListenUpload {
            library_id: LibraryId::new(library),
            listens: vec![NewListen {
                id: uuid::Uuid::now_v7().to_string(),
                track_id: track.clone(),
                started_at: "2026-07-13T12:00:00.000Z".into(),
                ended_at: "2026-07-13T12:03:00.000Z".into(),
                listened_seconds: 180.0,
                track_duration_seconds: Some(180.0),
                completion: "natural_end".into(),
            }],
        };
        let now = chrono::Utc::now().timestamp_millis();
        let (_, counters) = merge(&db, &phone, &upload, now).unwrap();
        assert_eq!(
            counters,
            [TrackCounters {
                track_id: track,
                play_count: 1,
                last_played_at: Some("2026-07-13T12:03:00.000Z".into()),
            }]
        );
        // The phone missed the answer and sends it again: nothing for the UI to do.
        let (merged, counters) = merge(&db, &phone, &upload, now).unwrap();
        assert_eq!(merged, Merged::Tracks(vec![]));
        assert!(counters.is_empty());
    }
}
