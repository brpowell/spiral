//! Offline download bookkeeping: what to download and delete, what the
//! device holds, and what to tell the host. See
//! `spiral_sync::replica::downloads` for the rules. The app does the
//! networking and the file I/O; it records each step here.

use crate::{Replica, SpiralError};
use spiral_sync::replica::downloads::{self as sync_downloads, now_ms};
use spiral_sync::{GroupDownloadStatus, OverrideState, PlanEdit, SwitchOffChoice};
use std::collections::HashMap;

/// An audio file the device holds and has verified.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HeldFile {
    pub track_id: String,
    /// The track's audio version it was downloaded at.
    pub audio_version: String,
    pub byte_size: u64,
    /// Relative to the app's downloads folder.
    pub file_name: String,
}

impl From<sync_downloads::HeldFile> for HeldFile {
    fn from(f: sync_downloads::HeldFile) -> Self {
        HeldFile {
            track_id: f.track_id,
            audio_version: f.audio_version,
            byte_size: f.byte_size,
            file_name: f.file_name,
        }
    }
}

impl From<HeldFile> for sync_downloads::HeldFile {
    fn from(f: HeldFile) -> Self {
        sync_downloads::HeldFile {
            track_id: f.track_id,
            audio_version: f.audio_version,
            byte_size: f.byte_size,
            file_name: f.file_name,
        }
    }
}

/// A track to download.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedDownload {
    pub track_id: String,
    /// Record the download with this audio version.
    pub audio_version: String,
    /// The catalog's file size, when known. `record_download` checks it.
    pub file_size: Option<u64>,
    /// Pinned by the user, not wanted by the auto switch.
    pub pinned: bool,
    /// The file held now at an older audio version. Keep playing it until
    /// the new one is recorded; `record_download` then returns its name.
    pub replaces: Option<HeldFile>,
}

impl From<sync_downloads::QueuedDownload> for QueuedDownload {
    fn from(q: sync_downloads::QueuedDownload) -> Self {
        QueuedDownload {
            track_id: q.track_id,
            audio_version: q.audio_version,
            file_size: q.file_size,
            pinned: q.pinned,
            replaces: q.replaces.map(Into::into),
        }
    }
}

/// Why a held file is to be removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RemovalReason {
    /// The plan no longer wants the track.
    NotWanted,
    /// The track was deleted from the library.
    NotInCatalog,
}

/// A held file to delete: call `record_removal`, then delete the file it
/// names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PendingRemoval {
    pub file: HeldFile,
    pub reason: RemovalReason,
}

impl From<sync_downloads::PendingRemoval> for PendingRemoval {
    fn from(p: sync_downloads::PendingRemoval) -> Self {
        PendingRemoval {
            file: p.file.into(),
            reason: match p.reason {
                sync_downloads::RemovalReason::NotWanted => RemovalReason::NotWanted,
                sync_downloads::RemovalReason::NotInCatalog => RemovalReason::NotInCatalog,
            },
        }
    }
}

/// The download plan in effect on the device, edits not yet sent included.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DownloadPlanInfo {
    /// The auto-download switch.
    pub auto: bool,
    /// Tracks pinned, by id. They may include tracks no longer in the
    /// catalog; those are never wanted.
    pub pinned: Vec<String>,
    /// Tracks excluded ("Remove download"), by id.
    pub excluded: Vec<String>,
    /// Whether the host has sent a plan yet. Before it has, this is the
    /// default plan with the device's edits applied.
    pub from_host: bool,
}

/// An edit to the download plan made on the device. Stamped with the
/// device's clock when recorded.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadPlanEdit {
    /// Download these tracks: pins each, replacing any exclusion.
    Pin { track_ids: Vec<String> },
    /// "Remove download": excludes each, replacing any pin. Never a library
    /// delete.
    Exclude { track_ids: Vec<String> },
    /// Auto-download on. `clear_exclusions` is "Include them too".
    SwitchOn { clear_exclusions: bool },
    /// Auto-download off. `keep_downloaded` pins every held track (the
    /// default); otherwise pins are cleared ("Remove all").
    SwitchOff { keep_downloaded: bool },
}

impl DownloadPlanEdit {
    fn at(self, at_ms: i64) -> PlanEdit {
        match self {
            DownloadPlanEdit::Pin { track_ids } => PlanEdit::Pin { track_ids, at_ms },
            DownloadPlanEdit::Exclude { track_ids } => PlanEdit::Exclude { track_ids, at_ms },
            DownloadPlanEdit::SwitchOn { clear_exclusions } => PlanEdit::SwitchOn {
                clear_exclusions,
                at_ms,
            },
            DownloadPlanEdit::SwitchOff { keep_downloaded } => PlanEdit::SwitchOff {
                downloaded: if keep_downloaded {
                    SwitchOffChoice::Keep
                } else {
                    SwitchOffChoice::RemoveAll
                },
                at_ms,
            },
        }
    }
}

/// Plan edits to send.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanPatchRequest {
    /// The JSON body of `PATCH /v1/devices/self/downloads/plan`.
    pub body: Vec<u8>,
    /// Pass to `plan_patch_answered_json` with the answer.
    pub through_seq: i64,
}

/// A held report to send.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HeldReportRequest {
    /// The JSON body of `PUT /v1/devices/self/downloads`. Pass it back to
    /// `held_report_answered_json` with the answer.
    pub body: Vec<u8>,
    /// A full inventory rather than a delta.
    pub is_inventory: bool,
}

/// What the host's answer to a held report means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HeldReportOutcome {
    /// Host and device agree.
    Acknowledged,
    /// Send `next_held_report()` again now: it is a full inventory.
    InventoryNeeded,
}

impl From<sync_downloads::HeldReportOutcome> for HeldReportOutcome {
    fn from(o: sync_downloads::HeldReportOutcome) -> Self {
        match o {
            sync_downloads::HeldReportOutcome::Acknowledged => HeldReportOutcome::Acknowledged,
            sync_downloads::HeldReportOutcome::InventoryNeeded => {
                HeldReportOutcome::InventoryNeeded
            }
        }
    }
}

/// One track's download state on this device, as the host's device page
/// shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum DownloadStatus {
    /// Wanted, and held at the catalog's current audio version.
    Downloaded,
    /// Wanted, and not held yet.
    Queued,
    /// Held, and not wanted: it will be deleted.
    Removing,
    /// Wanted, and held at an older audio version: the new audio will be
    /// fetched. The old file plays meanwhile.
    OutOfDate,
    /// Neither wanted nor held.
    NotDownloaded,
}

impl From<spiral_sync::DownloadStatus> for DownloadStatus {
    fn from(s: spiral_sync::DownloadStatus) -> Self {
        use spiral_sync::DownloadStatus as S;
        match s {
            S::Downloaded => DownloadStatus::Downloaded,
            S::Queued => DownloadStatus::Queued,
            S::Removing => DownloadStatus::Removing,
            S::OutOfDate => DownloadStatus::OutOfDate,
            S::NotDownloaded => DownloadStatus::NotDownloaded,
        }
    }
}

impl From<DownloadStatus> for spiral_sync::DownloadStatus {
    fn from(s: DownloadStatus) -> Self {
        use spiral_sync::DownloadStatus as S;
        match s {
            DownloadStatus::Downloaded => S::Downloaded,
            DownloadStatus::Queued => S::Queued,
            DownloadStatus::Removing => S::Removing,
            DownloadStatus::OutOfDate => S::OutOfDate,
            DownloadStatus::NotDownloaded => S::NotDownloaded,
        }
    }
}

/// How much of a group (an album, a playlist) is downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GroupCoverage {
    All,
    Some,
    None,
}

/// A group's tracks counted by download status. Offer Download while
/// `wanted < tracks`, and Remove download while `wanted > 0 || held > 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct GroupDownload {
    pub tracks: u32,
    /// Downloaded at the current audio version.
    pub downloaded: u32,
    /// Downloaded, queued or out of date.
    pub wanted: u32,
    /// On the device now: downloaded, out of date or removing.
    pub held: u32,
    /// All, some or none downloaded.
    pub coverage: GroupCoverage,
}

/// Counts a group's track statuses: pass each track's status (from
/// `download_statuses()`, `NotDownloaded` when it isn't there).
#[uniffi::export]
pub fn group_download_status(statuses: Vec<DownloadStatus>) -> GroupDownload {
    let group = GroupDownloadStatus::of(statuses.into_iter().map(Into::into));
    GroupDownload {
        tracks: group.tracks,
        downloaded: group.downloaded,
        wanted: group.wanted,
        held: group.held,
        coverage: match group.coverage() {
            spiral_sync::GroupCoverage::All => GroupCoverage::All,
            spiral_sync::GroupCoverage::Some => GroupCoverage::Some,
            spiral_sync::GroupCoverage::None => GroupCoverage::None,
        },
    }
}

/// What switching auto-download on would download, for its confirmation.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SwitchOnPreview {
    /// Tracks it would want: all but the excluded ones.
    pub tracks: u64,
    /// Their file sizes added up (unknown sizes count 0).
    pub bytes: u64,
    /// Of those, the bytes not on the device yet.
    pub bytes_to_download: u64,
    /// Excluded tracks ("removed earlier"), by id. They stay off unless
    /// the switch clears exclusions ("Include them too").
    pub excluded: Vec<String>,
    pub excluded_bytes: u64,
    pub excluded_bytes_to_download: u64,
}

impl From<sync_downloads::SwitchOnPreview> for SwitchOnPreview {
    fn from(p: sync_downloads::SwitchOnPreview) -> Self {
        SwitchOnPreview {
            tracks: p.tracks,
            bytes: p.bytes,
            bytes_to_download: p.bytes_to_download,
            excluded: p.excluded,
            excluded_bytes: p.excluded_bytes,
            excluded_bytes_to_download: p.excluded_bytes_to_download,
        }
    }
}

/// The files the device holds, counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct HeldSummary {
    pub files: u64,
    /// Their byte sizes added up: the space downloads use.
    pub bytes: u64,
}

/// Encoding a request body only fails on a bug: report it, don't panic.
fn body(encoded: serde_json::Result<Vec<u8>>) -> Result<Vec<u8>, SpiralError> {
    encoded.map_err(|e| SpiralError::InvalidResponse {
        message: e.to_string(),
    })
}

#[uniffi::export]
impl Replica {
    /// The download plan in effect: the host's last plan with the edits not
    /// yet acknowledged applied, so a tap shows at once.
    pub fn download_plan(&self) -> Result<DownloadPlanInfo, SpiralError> {
        let (plan, from_host) =
            self.with(|r| Ok((r.download_plan()?, r.host_download_plan()?.is_some())))?;
        let with_state = |state| {
            plan.tracks
                .keys()
                .filter(|id| plan.override_for(id) == Some(state))
                .cloned()
                .collect()
        };
        Ok(DownloadPlanInfo {
            auto: plan.auto,
            pinned: with_state(OverrideState::Pinned),
            excluded: with_state(OverrideState::Excluded),
            from_host,
        })
    }

    /// Every catalog track that is downloaded, queued, removing or out of
    /// date, by id, with the edits not yet sent applied. A track not here
    /// is not downloaded. One read for a whole list.
    pub fn download_statuses(&self) -> Result<HashMap<String, DownloadStatus>, SpiralError> {
        Ok(self
            .with(|r| r.download_statuses())?
            .into_iter()
            .map(|(id, s)| (id, s.into()))
            .collect())
    }

    /// What switching auto-download on would download, for its
    /// confirmation.
    pub fn switch_on_preview(&self) -> Result<SwitchOnPreview, SpiralError> {
        Ok(self.with(|r| r.switch_on_preview())?.into())
    }

    /// How many files are held and their bytes, without reading each one.
    pub fn held_summary(&self) -> Result<HeldSummary, SpiralError> {
        let (files, bytes) = self.with(|r| r.held_summary())?;
        Ok(HeldSummary { files, bytes })
    }

    /// Stores the JSON body of `GET /v1/devices/self/downloads/plan`. Edits
    /// not yet sent stay pending.
    pub fn store_download_plan_json(&self, json: Vec<u8>) -> Result<(), SpiralError> {
        self.with_mut(|r| r.store_download_plan_json(&json))
    }

    /// Records an edit made on the device, stamped now. It counts at once
    /// and goes to the host with the next `pending_plan_patch()`.
    pub fn edit_download_plan(&self, edit: DownloadPlanEdit) -> Result<(), SpiralError> {
        let edit = edit.at(now_ms());
        self.with_mut(|r| r.edit_download_plan(&edit))
    }

    /// Every edit not yet acknowledged, as one `PATCH` body; `nil` when
    /// there are none.
    pub fn pending_plan_patch(&self) -> Result<Option<PlanPatchRequest>, SpiralError> {
        self.with(|r| r.pending_plan_patch())?
            .map(|p| {
                Ok(PlanPatchRequest {
                    body: body(serde_json::to_vec(&p.patch))?,
                    through_seq: p.through_seq,
                })
            })
            .transpose()
    }

    /// Takes the host's answer to a `PATCH` (the whole plan, as JSON) and
    /// drops the edits it carried.
    pub fn plan_patch_answered_json(
        &self,
        through_seq: i64,
        json: Vec<u8>,
    ) -> Result<(), SpiralError> {
        self.with_mut(|r| r.plan_patch_answered_json(through_seq, &json))
    }

    /// The tracks to download, in order: pins first (earliest first), then
    /// tracks auto-download wants, by catalog order; missing tracks before
    /// out-of-date ones. Empty before the first snapshot.
    pub fn download_queue(&self) -> Result<Vec<QueuedDownload>, SpiralError> {
        Ok(self
            .with(|r| r.download_queue())?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// The held files to delete: unwanted or deleted from the library.
    /// Nothing is unwanted before the host has sent a plan.
    pub fn pending_removals(&self) -> Result<Vec<PendingRemoval>, SpiralError> {
        Ok(self
            .with(|r| r.pending_removals())?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// Records a downloaded, verified file. Returns the name of the file it
    /// replaced, to delete now. Throws `SizeMismatch` or `NotInCatalog`
    /// without recording anything: delete the new file.
    pub fn record_download(&self, file: HeldFile) -> Result<Option<String>, SpiralError> {
        let file = file.into();
        self.with_mut(|r| r.record_download(&file))
    }

    /// Stops holding a track (for a pending removal). Returns the file to
    /// delete now; `nil` if none was held.
    pub fn record_removal(&self, track_id: String) -> Result<Option<String>, SpiralError> {
        self.with_mut(|r| r.record_removal(&track_id))
    }

    /// A held file is gone from disk. The track stops being held and queues
    /// again if still wanted. True if it was held.
    pub fn record_missing(&self, track_id: String) -> Result<bool, SpiralError> {
        self.with_mut(|r| r.record_missing(&track_id))
    }

    /// Every held file, by track id.
    pub fn held_files(&self) -> Result<Vec<HeldFile>, SpiralError> {
        Ok(self
            .with(|r| r.held_files())?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// The file held for a track: play it when it is on disk.
    pub fn held_file(&self, track_id: String) -> Result<Option<HeldFile>, SpiralError> {
        Ok(self.with(|r| r.held_file(&track_id))?.map(Into::into))
    }

    /// The next `PUT /v1/devices/self/downloads` body: a delta with the
    /// held set's hash, or a full inventory after `InventoryNeeded`.
    pub fn next_held_report(&self) -> Result<HeldReportRequest, SpiralError> {
        let report = self.with(|r| r.next_held_report())?;
        Ok(HeldReportRequest {
            is_inventory: matches!(report, spiral_sync::HeldReport::Inventory(_)),
            body: body(serde_json::to_vec(&report))?,
        })
    }

    /// Takes the host's answer to a report: `sent` is the body that was
    /// sent, `response` the answer's JSON body.
    pub fn held_report_answered_json(
        &self,
        sent: Vec<u8>,
        response: Vec<u8>,
    ) -> Result<HeldReportOutcome, SpiralError> {
        Ok(self
            .with_mut(|r| r.held_report_answered_json(&sent, &response))?
            .into())
    }
}
