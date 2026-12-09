//! Offline download bookkeeping on the device: which files to fetch and
//! delete, what it holds, and what it still has to tell the host.
//!
//! There is no networking or file I/O here. The app's download engine asks
//! the [`Replica`] what to do, does it, and records what it did:
//!
//! 1. The plan: store the host's [`DownloadPlan`] from `GET` (or a `PATCH`
//!    answer) with [`Replica::store_download_plan`]. Edits made on the device
//!    go to an outbox ([`Replica::edit_download_plan`]) and count at once:
//!    [`Replica::download_plan`] is the host's plan with them applied. Send
//!    them with [`Replica::pending_plan_patch`] and hand the answer to
//!    [`Replica::plan_patch_answered`].
//! 2. Files: download each [`Replica::download_queue`] entry, verify it, and
//!    record it with [`Replica::record_download`]. Delete each
//!    [`Replica::pending_removals`] entry with [`Replica::record_removal`].
//!    A held file found missing on disk is [`Replica::record_missing`]; it
//!    queues again if it is still wanted.
//! 3. The report: send [`Replica::next_held_report`] with
//!    `PUT /v1/devices/self/downloads` and hand the answer to
//!    [`Replica::held_report_answered`].
//!
//! # Files
//!
//! Every method that stops holding a file returns its name, and the engine
//! deletes it after the call. A crash between the two leaves an orphan file
//! the replica no longer knows: at launch, delete any file in the downloads
//! folder that [`Replica::held_files`] doesn't name (and that isn't a
//! download in progress).
//!
//! Replaced audio (same track, new audio version) keeps the old file held and
//! playable until the new one is recorded. Give the new file its own name;
//! [`Replica::record_download`] then returns the old one to delete.
//!
//! # Guards
//!
//! Until the replica has a cursor (its first snapshot, or the one after
//! migration 2 filled in audio versions) the queue and the removal list are
//! empty: the catalog isn't there to compare with. Until a plan has come from
//! the host, nothing is removed for being unwanted: a missing plan isn't an
//! empty one.

use super::{read_cursor, Replica, ReplicaError, Result};
use crate::download_status::{download_status, DownloadStatus};
use crate::downloads::{
    DownloadPlan, EditTimeMs, HeldReport, HeldReportResponse, HeldSet, HeldTrack, OverrideState,
    PlanEdit, PlanPatch,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::BTreeMap;

/// An audio file the device holds and has verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldFile {
    pub track_id: String,
    /// The track's audio version the file was downloaded at.
    pub audio_version: String,
    pub byte_size: u64,
    /// Relative to the app's downloads folder.
    pub file_name: String,
}

/// A track to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedDownload {
    pub track_id: String,
    /// The catalog's audio version now: record the download with it.
    pub audio_version: String,
    /// The catalog's file size, when it knows it.
    pub file_size: Option<u64>,
    /// Pinned by the user, rather than wanted by the auto switch.
    pub pinned: bool,
    /// The file held now at an older audio version, if any. It stays held and
    /// playable until this download is recorded.
    pub replaces: Option<HeldFile>,
}

/// Why a held file is to be removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalReason {
    /// The plan no longer wants the track (removed, unpinned, or auto off).
    NotWanted,
    /// The track was deleted from the library.
    NotInCatalog,
}

/// A held file to delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRemoval {
    pub file: HeldFile,
    pub reason: RemovalReason,
}

/// Plan edits to send as `PATCH /v1/devices/self/downloads/plan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPlanPatch {
    /// The request body.
    pub patch: PlanPatch,
    /// The last outbox entry it holds: pass it to
    /// [`Replica::plan_patch_answered`]. Edits made after it stay pending.
    pub through_seq: i64,
}

/// What switching auto-download on would put on the device, for its
/// confirmation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwitchOnPreview {
    /// Catalog tracks auto-download would want: all but the excluded ones.
    pub tracks: u64,
    /// Their catalog file sizes added up; a track of unknown size counts 0.
    pub bytes: u64,
    /// Of those, the bytes not on the device yet at the catalog's version.
    pub bytes_to_download: u64,
    /// Catalog tracks excluded ("removed earlier"), in track id order. They
    /// stay off unless the switch clears exclusions ("Include them too").
    pub excluded: Vec<String>,
    /// Their file sizes added up.
    pub excluded_bytes: u64,
    /// Of those, the bytes not on the device yet.
    pub excluded_bytes_to_download: u64,
}

/// What the host's answer to a held report means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldReportOutcome {
    /// The host's copy matches the device's set.
    Acknowledged,
    /// The host needs a full inventory: send [`Replica::next_held_report`]
    /// again, which is now one.
    InventoryNeeded,
}

impl Replica {
    /// The plan in effect on the device: the host's last plan with the edits
    /// still in the outbox applied, so the UI shows a tap at once. The
    /// default plan (auto off, no overrides) before the host has sent one.
    pub fn download_plan(&self) -> Result<DownloadPlan> {
        let tx = self.conn.unchecked_transaction()?;
        let plan = effective_plan(&tx)?;
        tx.commit()?;
        Ok(plan)
    }

    /// The plan as the host last sent it; `None` before the first.
    pub fn host_download_plan(&self) -> Result<Option<DownloadPlan>> {
        read_host_plan(&self.conn)
    }

    /// Stores the host's plan (the body of `GET /v1/devices/self/downloads/plan`).
    /// Outbox edits stay pending and still apply on top of it.
    pub fn store_download_plan(&mut self, plan: &DownloadPlan) -> Result<()> {
        write_host_plan(&self.conn, plan)
    }

    /// [`Replica::store_download_plan`] for the JSON body.
    pub fn store_download_plan_json(&mut self, json: &[u8]) -> Result<()> {
        let plan: DownloadPlan = serde_json::from_slice(json)?;
        self.store_download_plan(&plan)
    }

    /// Adds an edit made on the device to the outbox. It counts in
    /// [`Replica::download_plan`] at once, and goes to the host with the next
    /// [`Replica::pending_plan_patch`].
    pub fn edit_download_plan(&mut self, edit: &PlanEdit) -> Result<()> {
        self.conn.execute(
            "INSERT INTO plan_outbox (edit_json) VALUES (?1)",
            [serde_json::to_string(edit)?],
        )?;
        Ok(())
    }

    /// Every outbox edit, as one `PATCH` body; `None` when there are none.
    pub fn pending_plan_patch(&self) -> Result<Option<PendingPlanPatch>> {
        let outbox = read_outbox(&self.conn)?;
        let Some(&(through_seq, _)) = outbox.last() else {
            return Ok(None);
        };
        Ok(Some(PendingPlanPatch {
            patch: PlanPatch {
                edits: outbox.into_iter().map(|(_, e)| e).collect(),
            },
            through_seq,
        }))
    }

    /// Stores the host's answer to a `PATCH` (its whole plan, the sent edits
    /// applied) and drops the sent edits, up to `through_seq`, from the
    /// outbox. Edits made since stay pending.
    pub fn plan_patch_answered(&mut self, through_seq: i64, plan: &DownloadPlan) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_host_plan(&tx, plan)?;
        tx.execute("DELETE FROM plan_outbox WHERE seq <= ?1", [through_seq])?;
        tx.commit()?;
        Ok(())
    }

    /// [`Replica::plan_patch_answered`] for the JSON body of the answer.
    pub fn plan_patch_answered_json(&mut self, through_seq: i64, json: &[u8]) -> Result<()> {
        let plan: DownloadPlan = serde_json::from_slice(json)?;
        self.plan_patch_answered(through_seq, &plan)
    }

    /// Every file the device holds, by track id.
    pub fn held_files(&self) -> Result<Vec<HeldFile>> {
        read_held_files(&self.conn)
    }

    /// The file held for `track_id`, if any: play it when it is on disk.
    pub fn held_file(&self, track_id: &str) -> Result<Option<HeldFile>> {
        Ok(self
            .conn
            .query_row(
                "SELECT track_id, audio_version, byte_size, file_name FROM held_files
                 WHERE track_id = ?1",
                [track_id],
                held_file_row,
            )
            .optional()?)
    }

    /// How many files the device holds and their bytes added up: the space
    /// downloads use, without reading each file.
    pub fn held_summary(&self) -> Result<(u64, u64)> {
        let (files, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM held_files",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((
            u64::try_from(files).unwrap_or(0),
            u64::try_from(bytes).unwrap_or(0),
        ))
    }

    /// The held set: each held track at its audio version.
    pub fn held_set(&self) -> Result<HeldSet> {
        read_held_set(&self.conn, "held_files")
    }

    /// Where each catalog track stands on this device
    /// ([`download_status`]), with the edits not yet sent applied. Tracks
    /// that are [`NotDownloaded`](DownloadStatus::NotDownloaded) are left
    /// out, so with auto-download off the map stays small.
    ///
    /// One read for a whole list: the plan, the held set and the catalog.
    pub fn download_statuses(&self) -> Result<BTreeMap<String, DownloadStatus>> {
        let tx = self.conn.unchecked_transaction()?;
        let plan = effective_plan(&tx)?;
        let held = read_held_set(&tx, "held_files")?;
        let catalog = read_catalog(&tx)?;
        tx.commit()?;
        Ok(catalog
            .into_iter()
            .filter_map(|t| {
                let status = download_status(&plan, &held, &t.id, Some(&t.audio_version));
                (status != DownloadStatus::NotDownloaded).then_some((t.id, status))
            })
            .collect())
    }

    /// What switching auto-download on would download: every catalog track
    /// that isn't excluded, and apart, the excluded ones. Pins are counted
    /// with the rest (they are wanted either way).
    pub fn switch_on_preview(&self) -> Result<SwitchOnPreview> {
        let tx = self.conn.unchecked_transaction()?;
        let plan = effective_plan(&tx)?;
        let held = read_held_set(&tx, "held_files")?;
        let catalog = read_catalog(&tx)?;
        tx.commit()?;
        let mut preview = SwitchOnPreview::default();
        for track in catalog {
            let size = track.file_size.unwrap_or(0);
            let missing = if held.audio_version(&track.id) == Some(track.audio_version.as_str()) {
                0
            } else {
                size
            };
            if plan.override_for(&track.id) == Some(OverrideState::Excluded) {
                preview.excluded_bytes += size;
                preview.excluded_bytes_to_download += missing;
                preview.excluded.push(track.id);
            } else {
                preview.tracks += 1;
                preview.bytes += size;
                preview.bytes_to_download += missing;
            }
        }
        Ok(preview)
    }

    /// The tracks to download, in order: pinned tracks first (earliest pin
    /// first), then tracks the auto switch wants, each in catalog (track id)
    /// order. Within each, tracks not held at all come before tracks held at
    /// an older audio version, which can already play.
    ///
    /// A track is queued when it is wanted and either isn't held or is held
    /// at an audio version other than the catalog's.
    pub fn download_queue(&self) -> Result<Vec<QueuedDownload>> {
        let tx = self.conn.unchecked_transaction()?;
        if read_cursor(&tx)?.is_none() {
            return Ok(Vec::new());
        }
        let plan = effective_plan(&tx)?;
        let held: BTreeMap<String, HeldFile> = read_held_files(&tx)?
            .into_iter()
            .map(|f| (f.track_id.clone(), f))
            .collect();
        let mut queue = Vec::new();
        for track in read_catalog(&tx)? {
            if !plan.wants(&track.id) {
                continue;
            }
            let replaces = match held.get(&track.id) {
                Some(f) if f.audio_version == track.audio_version => continue,
                other => other.cloned(),
            };
            let pin_at = match plan.tracks.get(&track.id) {
                Some(o) if plan.override_for(&track.id) == Some(OverrideState::Pinned) => {
                    Some(o.at_ms)
                }
                _ => None,
            };
            queue.push((pin_at, track, replaces));
        }
        tx.commit()?;
        // Catalog order is the read order; the sort is stable.
        queue.sort_by_key(|(pin_at, _, replaces)| {
            (pin_at.is_none(), replaces.is_some(), pin_at.unwrap_or(0))
        });
        Ok(queue
            .into_iter()
            .map(|(pin_at, t, replaces)| QueuedDownload {
                track_id: t.id,
                audio_version: t.audio_version,
                file_size: t.file_size,
                pinned: pin_at.is_some(),
                replaces,
            })
            .collect())
    }

    /// The held files to delete: tracks the plan no longer wants, and tracks
    /// deleted from the library. A file for a track that is still wanted at a
    /// newer audio version isn't here: it stays until the new one is recorded.
    pub fn pending_removals(&self) -> Result<Vec<PendingRemoval>> {
        let tx = self.conn.unchecked_transaction()?;
        if read_cursor(&tx)?.is_none() {
            return Ok(Vec::new());
        }
        let have_plan = read_host_plan(&tx)?.is_some();
        let plan = effective_plan(&tx)?;
        let catalog: BTreeMap<String, CatalogTrack> = read_catalog(&tx)?
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();
        let mut removals = Vec::new();
        for file in read_held_files(&tx)? {
            let reason = if !catalog.contains_key(&file.track_id) {
                RemovalReason::NotInCatalog
            } else if have_plan && !plan.wants(&file.track_id) {
                RemovalReason::NotWanted
            } else {
                continue;
            };
            removals.push(PendingRemoval { file, reason });
        }
        tx.commit()?;
        Ok(removals)
    }

    /// Records a downloaded, verified file for `file.track_id`. Returns the
    /// file it replaces, to delete now: one held for the track before under
    /// another name (an older audio version). `None` when there was none.
    ///
    /// When `file.audio_version` is the catalog's and the catalog knows the
    /// size, `file.byte_size` must match it: otherwise this is a
    /// [`ReplicaError::SizeMismatch`]. A track no longer in the catalog is
    /// [`ReplicaError::NotInCatalog`]. Either way nothing is recorded and the
    /// old file stays held: delete the new file.
    pub fn record_download(&mut self, file: &HeldFile) -> Result<Option<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let catalog: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT audio_version, file_size FROM tracks WHERE id = ?1",
                [&file.track_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((version, size)) = catalog else {
            return Err(ReplicaError::NotInCatalog {
                track_id: file.track_id.clone(),
            });
        };
        if let Some(expected) = size.and_then(|s| u64::try_from(s).ok()) {
            if version == file.audio_version && expected != file.byte_size {
                return Err(ReplicaError::SizeMismatch {
                    track_id: file.track_id.clone(),
                    expected,
                    actual: file.byte_size,
                });
            }
        }
        let old: Option<String> = tx
            .query_row(
                "SELECT file_name FROM held_files WHERE track_id = ?1",
                [&file.track_id],
                |r| r.get(0),
            )
            .optional()?;
        let byte_size = i64::try_from(file.byte_size).unwrap_or(i64::MAX);
        tx.execute(
            "INSERT INTO held_files (track_id, audio_version, byte_size, file_name)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (track_id) DO UPDATE SET audio_version = excluded.audio_version,
                 byte_size = excluded.byte_size, file_name = excluded.file_name",
            params![file.track_id, file.audio_version, byte_size, file.file_name],
        )?;
        tx.commit()?;
        Ok(old.filter(|name| *name != file.file_name))
    }

    /// Records that the device no longer holds `track_id`, for a
    /// [`Replica::pending_removals`] entry. Returns the file to delete now;
    /// `None` if nothing was held.
    pub fn record_removal(&mut self, track_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "DELETE FROM held_files WHERE track_id = ?1 RETURNING file_name",
                [track_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Records that a held file is gone from disk (a restore, cleared data).
    /// The track stops being held, so it queues again if it is still wanted,
    /// and the next report tells the host. True if it was held.
    pub fn record_missing(&mut self, track_id: &str) -> Result<bool> {
        Ok(self.record_removal(track_id)?.is_some())
    }

    /// The next `PUT /v1/devices/self/downloads` body: a delta from the set
    /// the host last acknowledged, with the hash of the whole held set, or a
    /// full inventory once the host has asked for one. An empty delta just
    /// checks that host and device agree.
    pub fn next_held_report(&self) -> Result<HeldReport> {
        let tx = self.conn.unchecked_transaction()?;
        let held = read_held_set(&tx, "held_files")?;
        let report = if read_inventory_needed(&tx)? {
            HeldReport::Inventory(held.to_inventory())
        } else {
            let reported = read_held_set(&tx, "held_reported")?;
            HeldReport::Delta(crate::downloads::HeldDelta {
                added: held
                    .iter()
                    .filter(|t| reported.audio_version(&t.track_id) != Some(&t.audio_version))
                    .collect(),
                removed: reported
                    .track_ids()
                    .filter(|id| !held.contains(id))
                    .map(str::to_owned)
                    .collect(),
                hash: held.hash(),
            })
        };
        tx.commit()?;
        Ok(report)
    }

    /// Takes the host's answer to `sent`, a report from
    /// [`Replica::next_held_report`]. On `ok` the host holds the set `sent`
    /// described, and the next delta starts from it. On `inventory_needed`
    /// the next report is a full inventory.
    pub fn held_report_answered(
        &mut self,
        sent: &HeldReport,
        response: HeldReportResponse,
    ) -> Result<HeldReportOutcome> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = match (sent, response) {
            (HeldReport::Inventory(_), HeldReportResponse::InventoryNeeded) => {
                return Err(ReplicaError::InventoryRefused);
            }
            (_, HeldReportResponse::InventoryNeeded) => {
                tx.execute("UPDATE download_state SET inventory_needed = 1", [])?;
                HeldReportOutcome::InventoryNeeded
            }
            (sent, HeldReportResponse::Ok) => {
                let acked = match sent {
                    HeldReport::Inventory(inventory) => inventory.clone().into_set(),
                    HeldReport::Delta(delta) => {
                        let mut set = read_held_set(&tx, "held_reported")?;
                        set.apply_delta(delta);
                        set
                    }
                };
                tx.execute("DELETE FROM held_reported", [])?;
                for t in acked.iter() {
                    tx.execute(
                        "INSERT INTO held_reported (track_id, audio_version) VALUES (?1, ?2)",
                        params![t.track_id, t.audio_version],
                    )?;
                }
                tx.execute("UPDATE download_state SET inventory_needed = 0", [])?;
                HeldReportOutcome::Acknowledged
            }
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// [`Replica::held_report_answered`] for the JSON bodies: the one sent
    /// and the host's answer.
    pub fn held_report_answered_json(
        &mut self,
        sent: &[u8],
        response: &[u8],
    ) -> Result<HeldReportOutcome> {
        let sent: HeldReport = serde_json::from_slice(sent)?;
        let response: HeldReportResponse = serde_json::from_slice(response)?;
        self.held_report_answered(&sent, response)
    }
}

/// The catalog fields downloads read.
struct CatalogTrack {
    id: String,
    audio_version: String,
    file_size: Option<u64>,
}

/// Every catalog track, in track id order.
fn read_catalog(conn: &Connection) -> Result<Vec<CatalogTrack>> {
    let mut stmt =
        conn.prepare_cached("SELECT id, audio_version, file_size FROM tracks ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok(CatalogTrack {
            id: r.get(0)?,
            audio_version: r.get(1)?,
            file_size: r
                .get::<_, Option<i64>>(2)?
                .and_then(|s| u64::try_from(s).ok()),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn held_file_row(r: &rusqlite::Row) -> rusqlite::Result<HeldFile> {
    let size: i64 = r.get(2)?;
    Ok(HeldFile {
        track_id: r.get(0)?,
        audio_version: r.get(1)?,
        byte_size: u64::try_from(size)
            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(2, size))?,
        file_name: r.get(3)?,
    })
}

fn read_held_files(conn: &Connection) -> Result<Vec<HeldFile>> {
    let mut stmt = conn.prepare_cached(
        "SELECT track_id, audio_version, byte_size, file_name FROM held_files ORDER BY track_id",
    )?;
    let rows = stmt.query_map([], held_file_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `table` is `held_files` or `held_reported`.
fn read_held_set(conn: &Connection, table: &str) -> Result<HeldSet> {
    let mut stmt = conn.prepare_cached(&format!("SELECT track_id, audio_version FROM {table}"))?;
    let rows = stmt.query_map([], |r| {
        Ok(HeldTrack {
            track_id: r.get(0)?,
            audio_version: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<HeldSet>>()?)
}

fn read_host_plan(conn: &Connection) -> Result<Option<DownloadPlan>> {
    let json: Option<String> = conn.query_row(
        "SELECT plan_json FROM download_state WHERE id = 1",
        [],
        |r| r.get(0),
    )?;
    Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
}

fn write_host_plan(conn: &Connection, plan: &DownloadPlan) -> Result<()> {
    conn.execute(
        "UPDATE download_state SET plan_json = ?1 WHERE id = 1",
        [serde_json::to_string(plan)?],
    )?;
    Ok(())
}

fn read_inventory_needed(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT inventory_needed FROM download_state WHERE id = 1",
        [],
        |r| r.get(0),
    )?)
}

fn read_outbox(conn: &Connection) -> Result<Vec<(i64, PlanEdit)>> {
    let mut stmt = conn.prepare_cached("SELECT seq, edit_json FROM plan_outbox ORDER BY seq")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (seq, json) = row?;
        out.push((seq, serde_json::from_str(&json)?));
    }
    Ok(out)
}

/// The host's plan (or the default) with the outbox applied. A switch-off
/// that keeps downloads pins what the device holds now, as the host will.
fn effective_plan(conn: &Connection) -> Result<DownloadPlan> {
    let mut plan = read_host_plan(conn)?.unwrap_or_default();
    let outbox = read_outbox(conn)?;
    if !outbox.is_empty() {
        let held = read_held_set(conn, "held_files")?;
        plan.apply_all(outbox.iter().map(|(_, e)| e), &held);
    }
    Ok(plan)
}

/// Unix milliseconds now, for stamping an edit made on the device.
pub fn now_ms() -> EditTimeMs {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| EditTimeMs::try_from(d.as_millis()).unwrap_or(EditTimeMs::MAX))
        .unwrap_or(0)
}
