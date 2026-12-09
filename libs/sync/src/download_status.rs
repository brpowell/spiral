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
}
