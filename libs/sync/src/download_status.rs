//! Where one track stands on one device: what a host's device page shows
//! next to each track. Pure: it reads a plan, a held set and the catalog.

use crate::downloads::{DownloadPlan, HeldSet};
use serde::{Deserialize, Serialize};

/// One track's download state on one device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    /// Wanted, and held at the catalog's current audio version.
    Downloaded,
    /// Wanted, and not held yet: the device will fetch it.
    Queued,
    /// Held, and not wanted: the device will delete it.
    Removing,
    /// Wanted, and held at another audio version: the device will fetch the
    /// new audio.
    OutOfDate,
    /// Neither wanted nor held.
    NotDownloaded,
}

/// Where `track_id` stands on a device with this `plan` and `held` set.
///
/// `current_audio_version` is the track's
/// [`audio_version`](crate::Track::audio_version) in the catalog now, or
/// `None` when the catalog no longer has the track: a deleted track is
/// never wanted, so it is [`Removing`](DownloadStatus::Removing) while the
/// device still holds it. Versions are compared only for equality.
pub fn download_status(
    plan: &DownloadPlan,
    held: &HeldSet,
    track_id: &str,
    current_audio_version: Option<&str>,
) -> DownloadStatus {
    let wanted = current_audio_version.is_some() && plan.wants(track_id);
    match (wanted, held.audio_version(track_id)) {
        (true, Some(v)) if Some(v) == current_audio_version => DownloadStatus::Downloaded,
        (true, Some(_)) => DownloadStatus::OutOfDate,
        (true, None) => DownloadStatus::Queued,
        (false, Some(_)) => DownloadStatus::Removing,
        (false, None) => DownloadStatus::NotDownloaded,
    }
}

/// How much of a group (an album, a playlist) is downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupCoverage {
    /// Every track is [`Downloaded`](DownloadStatus::Downloaded). Never for
    /// an empty group.
    All,
    /// Some tracks are downloaded, not all.
    Some,
    /// No track is downloaded (or the group is empty).
    None,
}

/// A group's tracks by download status, for its Download and Remove
/// download actions: offer Download while `wanted < tracks`, and Remove
/// download while `wanted > 0` or `held > 0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GroupDownloadStatus {
    pub tracks: u32,
    /// [`Downloaded`](DownloadStatus::Downloaded).
    pub downloaded: u32,
    /// Wanted on the device: downloaded, queued or out of date.
    pub wanted: u32,
    /// On the device now, wanted or not: downloaded, out of date or removing.
    pub held: u32,
}

impl GroupDownloadStatus {
    /// Counts the statuses of a group's tracks.
    pub fn of(statuses: impl IntoIterator<Item = DownloadStatus>) -> GroupDownloadStatus {
        use DownloadStatus::*;
        let mut group = GroupDownloadStatus::default();
        for status in statuses {
            group.tracks += 1;
            group.downloaded += u32::from(status == Downloaded);
            group.wanted += u32::from(matches!(status, Downloaded | Queued | OutOfDate));
            group.held += u32::from(matches!(status, Downloaded | OutOfDate | Removing));
        }
        group
    }

    /// All, some or none of the tracks downloaded.
    pub fn coverage(&self) -> GroupCoverage {
        match self.downloaded {
            0 => GroupCoverage::None,
            n if n == self.tracks => GroupCoverage::All,
            _ => GroupCoverage::Some,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloads::PlanEdit;

    fn plan(pinned: &[&str], excluded: &[&str], auto: bool) -> DownloadPlan {
        let mut plan = DownloadPlan::default();
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        plan.apply_all(
            &[
                PlanEdit::SwitchOn {
                    clear_exclusions: false,
                    at_ms: 1,
                },
                PlanEdit::Pin {
                    track_ids: ids(pinned),
                    at_ms: 2,
                },
                PlanEdit::Exclude {
                    track_ids: ids(excluded),
                    at_ms: 2,
                },
            ],
            &HeldSet::new(),
        );
        plan.auto = auto;
        plan
    }

    #[test]
    fn each_status() {
        let plan = plan(&["a", "b", "c"], &["d"], false);
        let mut held = HeldSet::new();
        held.insert("a", "1");
        held.insert("b", "1");
        held.insert("d", "1");
        held.insert("e", "1");
        held.insert("gone", "1");
        let status = |id, v| download_status(&plan, &held, id, v);
        assert_eq!(status("a", Some("1")), DownloadStatus::Downloaded);
        assert_eq!(status("b", Some("2")), DownloadStatus::OutOfDate);
        assert_eq!(status("c", Some("1")), DownloadStatus::Queued);
        assert_eq!(status("d", Some("1")), DownloadStatus::Removing);
        // Held but not pinned, with auto off.
        assert_eq!(status("e", Some("1")), DownloadStatus::Removing);
        assert_eq!(status("f", Some("1")), DownloadStatus::NotDownloaded);
        // Deleted from the catalog: never wanted, pinned or not.
        assert_eq!(status("gone", None), DownloadStatus::Removing);
        assert_eq!(status("c", None), DownloadStatus::NotDownloaded);
    }

    #[test]
    fn auto_wants_everything_but_exclusions() {
        let plan = plan(&[], &["d"], true);
        let mut held = HeldSet::new();
        held.insert("d", "1");
        held.insert("e", "1");
        let status = |id, v| download_status(&plan, &held, id, v);
        assert_eq!(status("e", Some("1")), DownloadStatus::Downloaded);
        assert_eq!(status("f", Some("1")), DownloadStatus::Queued);
        assert_eq!(status("d", Some("1")), DownloadStatus::Removing);
    }

    #[test]
    fn groups_count_and_cover() {
        use DownloadStatus::*;
        let empty = GroupDownloadStatus::of([]);
        assert_eq!(empty.coverage(), GroupCoverage::None);
        let all = GroupDownloadStatus::of([Downloaded, Downloaded]);
        assert_eq!(all.coverage(), GroupCoverage::All);
        let mixed =
            GroupDownloadStatus::of([Downloaded, Queued, OutOfDate, Removing, NotDownloaded]);
        assert_eq!(
            mixed,
            GroupDownloadStatus {
                tracks: 5,
                downloaded: 1,
                wanted: 3,
                held: 3,
            }
        );
        assert_eq!(mixed.coverage(), GroupCoverage::Some);
        assert_eq!(
            GroupDownloadStatus::of([Queued, Removing]).coverage(),
            GroupCoverage::None
        );
    }
}
