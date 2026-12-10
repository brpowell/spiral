//! A device's downloads as its page on the host shows them: every track in
//! the library with where it stands on the device, and the host's edits to
//! the device's download plan.
//!
//! The plan and the held set live in the device store (host-api); the
//! catalog is `Library.db`. [`device_downloads`] joins them, one page at a
//! time, so a big library never crosses to the UI whole.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use spiral_sync::{
    download_status, DownloadPlan, DownloadStatus, HeldSet, OverrideState, PlanEdit,
    SwitchOffChoice,
};
use std::collections::HashSet;

/// Emitted, with no payload, after any change to a device's download plan
/// or held set: a page edit here, or the device reporting. The open device
/// page reloads.
pub const DOWNLOADS_EVENT: &str = "library-host://downloads";

/// The most rows one page carries.
pub const MAX_PAGE: usize = 1000;

/// The most pages one read returns: the page's reload asks for the pages
/// on screen and those holding selected rows, in one catalog read.
pub const MAX_RANGES: usize = 64;

/// A track in the library, as the device page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTrack {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// `None` while the scanner hasn't measured it.
    pub file_size: Option<u64>,
    /// As devices get it in the catalog: compared only for equality.
    pub audio_version: String,
}

/// Every track in `Library.db`, in library order (album artist, album,
/// disc, track). The same tracks devices get in their catalog.
pub fn read_catalog(conn: &Connection) -> rusqlite::Result<Vec<CatalogTrack>> {
    let mut statement = conn.prepare(
        "SELECT id, title, artist, album, file_size, audio_version FROM tracks
         ORDER BY COALESCE(NULLIF(album_artist, ''), artist) COLLATE NOCASE,
                  album COLLATE NOCASE, disc_number, track_number,
                  title COLLATE NOCASE, id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(CatalogTrack {
            id: row.get(0)?,
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            // -1 marks a size not read yet.
            file_size: row
                .get::<_, Option<i64>>(4)?
                .and_then(|size| u64::try_from(size).ok()),
            // An integer in the desktop schema; text in the catalog, as
            // host-api serves it.
            audio_version: row.get::<_, i64>(5)?.to_string(),
        })
    })?;
    rows.collect()
}

/// [`DownloadStatus`], as the UI names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackDownloadStatus {
    Downloaded,
    Queued,
    Removing,
    OutOfDate,
    NotDownloaded,
}

impl From<DownloadStatus> for TrackDownloadStatus {
    fn from(status: DownloadStatus) -> Self {
        match status {
            DownloadStatus::Downloaded => Self::Downloaded,
            DownloadStatus::Queued => Self::Queued,
            DownloadStatus::Removing => Self::Removing,
            DownloadStatus::OutOfDate => Self::OutOfDate,
            DownloadStatus::NotDownloaded => Self::NotDownloaded,
        }
    }
}

/// Which pages of a device's tracks to read, all from one catalog read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsQuery {
    /// Only tracks with this status; all of them when `None`.
    pub status: Option<TrackDownloadStatus>,
    /// At most [`MAX_RANGES`]; any past it are left out.
    pub ranges: Vec<PageRange>,
}

/// A run of rows in the filtered list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRange {
    pub offset: usize,
    /// At most [`MAX_PAGE`].
    pub limit: usize,
}

/// The rows of one [`PageRange`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsPage {
    pub offset: usize,
    pub tracks: Vec<DownloadTrack>,
}

/// One row of the device page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadTrack {
    pub id: String,
    /// `None` for a track the library no longer has that the device still
    /// holds: it is [`Removing`](TrackDownloadStatus::Removing).
    pub title: Option<String>,
    /// `None` when the library doesn't know it.
    pub artist: Option<String>,
    pub album: Option<String>,
    pub file_size: Option<u64>,
    pub status: TrackDownloadStatus,
}

/// How many tracks have each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusCounts {
    pub downloaded: usize,
    pub queued: usize,
    pub removing: usize,
    pub out_of_date: usize,
    pub not_downloaded: usize,
}

impl StatusCounts {
    fn add(&mut self, status: TrackDownloadStatus) {
        let count = match status {
            TrackDownloadStatus::Downloaded => &mut self.downloaded,
            TrackDownloadStatus::Queued => &mut self.queued,
            TrackDownloadStatus::Removing => &mut self.removing,
            TrackDownloadStatus::OutOfDate => &mut self.out_of_date,
            TrackDownloadStatus::NotDownloaded => &mut self.not_downloaded,
        };
        *count += 1;
    }
}

/// What switching auto-download on would send: the tracks still to
/// download and their size, with excluded tracks left off or included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchOnPreview {
    /// Tracks the user removed earlier: they stay off unless included.
    pub excluded: usize,
    /// Tracks to download, exclusions kept.
    pub tracks: usize,
    /// Their size in bytes, as far as it is known.
    pub bytes: u64,
    /// Tracks to download with the exclusions cleared.
    pub tracks_with_excluded: usize,
    pub bytes_with_excluded: u64,
}

/// A page of a device's tracks, with the totals the page needs whatever
/// the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDownloads {
    /// The auto-download switch.
    pub auto: bool,
    /// Over every track, whatever the filter.
    pub counts: StatusCounts,
    /// Tracks matching the filter: the length of the whole list.
    pub total: usize,
    /// One per range asked for, in the same order.
    pub pages: Vec<DownloadsPage>,
    pub switch_on: SwitchOnPreview,
}

/// The tracks of `catalog` (then any the device holds that the library no
/// longer has, by id) with their status on a device with `plan` and `held`,
/// filtered and paged by `query`.
pub fn device_downloads(
    catalog: &[CatalogTrack],
    plan: &DownloadPlan,
    held: &HeldSet,
    query: &DownloadsQuery,
) -> DeviceDownloads {
    let ranges: Vec<PageRange> = query
        .ranges
        .iter()
        .take(MAX_RANGES)
        .map(|range| PageRange {
            offset: range.offset,
            limit: range.limit.min(MAX_PAGE),
        })
        .collect();
    let mut pages: Vec<DownloadsPage> = ranges
        .iter()
        .map(|range| DownloadsPage {
            offset: range.offset,
            tracks: Vec::new(),
        })
        .collect();
    let mut counts = StatusCounts::default();
    let mut switch_on = SwitchOnPreview::default();
    let mut total = 0;
    let mut page = |row: DownloadTrack| {
        counts.add(row.status);
        if query.status.is_some_and(|wanted| wanted != row.status) {
            return;
        }
        for (range, page) in ranges.iter().zip(pages.iter_mut()) {
            if total >= range.offset && total - range.offset < range.limit {
                page.tracks.push(row.clone());
            }
        }
        total += 1;
    };

    let mut in_catalog = HashSet::with_capacity(catalog.len());
    for track in catalog {
        in_catalog.insert(track.id.as_str());
        let current = Some(track.audio_version.as_str());
        let status = download_status(plan, held, &track.id, current).into();

        // Switching on wants every track not excluded; those not held at
        // the current version are still to download.
        if held.audio_version(&track.id) != current {
            let size = track.file_size.unwrap_or(0);
            switch_on.tracks_with_excluded += 1;
            switch_on.bytes_with_excluded += size;
            if plan.override_for(&track.id) != Some(OverrideState::Excluded) {
                switch_on.tracks += 1;
                switch_on.bytes += size;
            }
        }
        if plan.override_for(&track.id) == Some(OverrideState::Excluded) {
            switch_on.excluded += 1;
        }

        page(DownloadTrack {
            id: track.id.clone(),
            title: Some(track.title.clone()),
            artist: track.artist.clone(),
            album: track.album.clone(),
            file_size: track.file_size,
            status,
        });
    }
    // Held, and gone from the library: the device will delete them.
    for gone in held.track_ids().filter(|id| !in_catalog.contains(id)) {
        page(DownloadTrack {
            id: gone.to_owned(),
            title: None,
            artist: None,
            album: None,
            file_size: None,
            status: download_status(plan, held, gone, None).into(),
        });
    }

    DeviceDownloads {
        auto: plan.auto,
        counts,
        total,
        pages,
        switch_on,
    }
}

/// An edit from the device page. The host stamps it with its own clock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DownloadsEdit {
    /// Send these tracks: pins each, clearing any exclusion.
    Pin { track_ids: Vec<String> },
    /// Take these tracks off the device: excludes each, clearing any pin.
    Exclude { track_ids: Vec<String> },
    /// Auto-download on; `clear_exclusions` is "Include them too".
    SwitchOn { clear_exclusions: bool },
    /// Auto-download off; `keep` keeps the downloaded files (pins them),
    /// otherwise they are removed.
    SwitchOff { keep: bool },
}

impl DownloadsEdit {
    /// The plan edit, with a placeholder time the store replaces.
    pub fn into_plan_edit(self) -> PlanEdit {
        let at_ms = 0;
        match self {
            DownloadsEdit::Pin { track_ids } => PlanEdit::Pin { track_ids, at_ms },
            DownloadsEdit::Exclude { track_ids } => PlanEdit::Exclude { track_ids, at_ms },
            DownloadsEdit::SwitchOn { clear_exclusions } => PlanEdit::SwitchOn {
                clear_exclusions,
                at_ms,
            },
            DownloadsEdit::SwitchOff { keep } => PlanEdit::SwitchOff {
                downloaded: if keep {
                    SwitchOffChoice::Keep
                } else {
                    SwitchOffChoice::RemoveAll
                },
                at_ms,
            },
        }
    }
}

/// Switches auto-download on for tracks added from now on: every track of
/// `catalog` that `plan` doesn't want already is excluded, so nothing more
/// downloads until the library grows.
pub fn switch_on_for_new_tracks(catalog: &[CatalogTrack], plan: &DownloadPlan) -> Vec<PlanEdit> {
    let track_ids = catalog
        .iter()
        .filter(|track| !plan.wants(&track.id))
        .map(|track| track.id.clone())
        .collect();
    vec![
        DownloadsEdit::Exclude { track_ids }.into_plan_edit(),
        DownloadsEdit::SwitchOn {
            clear_exclusions: false,
        }
        .into_plan_edit(),
    ]
}

#[cfg(test)]
mod tests;
