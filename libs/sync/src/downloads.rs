//! Offline downloads: which tracks a device should store, and which it does.
//!
//! The host keeps a [`DownloadPlan`] per device: an auto-download switch, off
//! by default, plus one override per track, pinned or excluded. The plan is
//! edited on the host's device page or on the device ([`PlanEdit`]), and the
//! later edit wins per track. [`wanted_set`] resolves a plan against the
//! catalog, so host and device always agree on what is wanted.
//!
//! The device alone writes its [`HeldSet`]: each track it has stored and
//! verified, with the track's audio version. It reports additions and
//! removals ([`HeldDelta`]) with a hash of the whole set; on a mismatch the
//! host asks for a full inventory ([`HeldInventory`]).
//!
//! An audio version is an opaque string from the catalog
//! ([`Track::audio_version`](crate::Track::audio_version)), compared only for
//! equality, never ordered.
//!
//! # Edit times
//!
//! Every edit carries `at_ms`, Unix milliseconds on the clock of whoever made
//! it. A later edit replaces an earlier one, whatever order they arrive in: a
//! device that edits while offline and syncs later gets the same plan as if
//! its edits had arrived on time. Edits at the same time break the tie the
//! same way in any order: an exclusion beats a pin, switching off beats
//! switching on, and a bulk clear beats a pin or exclusion it would clear.
//! Each of these leaves the device storing less.
//!
//! Hosts should clamp a time ahead of their own clock to it, so a device with
//! a fast clock can't make its edits unbeatable.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Unix milliseconds, when an edit was made.
pub type EditTimeMs = i64;

/// One device's download plan: the body of `GET /v1/devices/self/downloads/plan`,
/// and of the answer to a `PATCH` of it.
///
/// Apply edits with [`DownloadPlan::apply`]; read it with [`wanted_set`] or
/// [`DownloadPlan::override_for`]. Applying the same edits in any order gives
/// the same plan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadPlan {
    /// The auto-download switch. With it on, the whole library is wanted
    /// except excluded tracks; with it off, only pinned tracks.
    pub auto: bool,
    /// When `auto` was last switched (0 if never).
    #[serde(default)]
    pub auto_at_ms: EditTimeMs,
    /// When pins were last cleared ("Remove all" on switching off; 0 if
    /// never). A pin made at or before it has no effect.
    #[serde(default)]
    pub pins_cleared_at_ms: EditTimeMs,
    /// When exclusions were last cleared ("Download everything" on switching on;
    /// 0 if never). An exclusion made at or before it has no effect.
    #[serde(default)]
    pub exclusions_cleared_at_ms: EditTimeMs,
    /// The latest override edit of each track, by track id. An entry older
    /// than its kind's clear time stays, but has no effect: read overrides
    /// with [`DownloadPlan::override_for`].
    #[serde(default)]
    pub tracks: BTreeMap<String, TrackOverride>,
}

/// A track's latest override edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackOverride {
    pub state: OverrideState,
    pub at_ms: EditTimeMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideState {
    /// Wanted whatever the switch says (unless the track is deleted).
    Pinned,
    /// Never wanted, even with auto on.
    Excluded,
}

/// One edit to a download plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PlanEdit {
    /// Adding tracks: pins each one, replacing any exclusion.
    Pin {
        track_ids: Vec<String>,
        at_ms: EditTimeMs,
    },
    /// Removing tracks (on the host's device page, or "Remove download" on
    /// the device): excludes each one, replacing any pin.
    Exclude {
        track_ids: Vec<String>,
        at_ms: EditTimeMs,
    },
    /// Switching auto-download on. `clear_exclusions` is "Download everything":
    /// it clears every exclusion made at or before this edit.
    SwitchOn {
        clear_exclusions: bool,
        at_ms: EditTimeMs,
    },
    /// Switching auto-download off, choosing what happens to the files the
    /// device holds.
    SwitchOff {
        downloaded: SwitchOffChoice,
        at_ms: EditTimeMs,
    },
}

impl PlanEdit {
    pub fn at_ms(&self) -> EditTimeMs {
        match self {
            PlanEdit::Pin { at_ms, .. }
            | PlanEdit::Exclude { at_ms, .. }
            | PlanEdit::SwitchOn { at_ms, .. }
            | PlanEdit::SwitchOff { at_ms, .. } => *at_ms,
        }
    }
}

/// What switching auto-download off does with downloaded files. Exclusions
/// stay either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchOffChoice {
    /// The default: pins every held track, so it stays on the device.
    Keep,
    /// Clears every pin made at or before the switch, so nothing pinned
    /// then is wanted any more.
    RemoveAll,
}

/// The body of `PATCH /v1/devices/self/downloads/plan`: edits, applied in
/// order. The host answers with the whole [`DownloadPlan`] after them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPatch {
    pub edits: Vec<PlanEdit>,
}

impl DownloadPlan {
    /// Applies one edit (see the module docs for which edit wins). `held` is
    /// the device's held set as the editor knows it: only
    /// [`SwitchOffChoice::Keep`] reads it.
    ///
    /// A switch's clear or Keep is an edit at the switch's time, so it takes
    /// effect even when a later switch has already arrived; only the switch
    /// position follows the later one.
    pub fn apply(&mut self, edit: &PlanEdit, held: &HeldSet) {
        match edit {
            PlanEdit::Pin { track_ids, at_ms } => {
                for id in track_ids {
                    self.set_override(id, OverrideState::Pinned, *at_ms);
                }
            }
            PlanEdit::Exclude { track_ids, at_ms } => {
                for id in track_ids {
                    self.set_override(id, OverrideState::Excluded, *at_ms);
                }
            }
            PlanEdit::SwitchOn {
                clear_exclusions,
                at_ms,
            } => {
                // Strictly later: switching off wins a tie.
                if *at_ms > self.auto_at_ms {
                    self.auto = true;
                    self.auto_at_ms = *at_ms;
                }
                if *clear_exclusions {
                    self.exclusions_cleared_at_ms = self.exclusions_cleared_at_ms.max(*at_ms);
                }
            }
            PlanEdit::SwitchOff { downloaded, at_ms } => {
                if *at_ms >= self.auto_at_ms {
                    self.auto = false;
                    self.auto_at_ms = *at_ms;
                }
                match downloaded {
                    SwitchOffChoice::Keep => {
                        for id in held.track_ids() {
                            self.set_override(id, OverrideState::Pinned, *at_ms);
                        }
                    }
                    SwitchOffChoice::RemoveAll => {
                        self.pins_cleared_at_ms = self.pins_cleared_at_ms.max(*at_ms);
                    }
                }
            }
        }
    }

    /// Applies each edit in order.
    pub fn apply_all<'a>(&mut self, edits: impl IntoIterator<Item = &'a PlanEdit>, held: &HeldSet) {
        for edit in edits {
            self.apply(edit, held);
        }
    }

    /// The track's override in effect: `None` when it has none, or its latest
    /// edit was cleared since.
    pub fn override_for(&self, track_id: &str) -> Option<OverrideState> {
        let o = self.tracks.get(track_id)?;
        let cleared_at = match o.state {
            OverrideState::Pinned => self.pins_cleared_at_ms,
            OverrideState::Excluded => self.exclusions_cleared_at_ms,
        };
        // A clear beats an edit at its own time.
        (o.at_ms > cleared_at).then_some(o.state)
    }

    /// Whether a track that is in the catalog is wanted. Don't ask for a
    /// deleted track: it is never wanted, whatever the plan says.
    pub fn wants(&self, track_id: &str) -> bool {
        match self.override_for(track_id) {
            Some(OverrideState::Pinned) => true,
            Some(OverrideState::Excluded) => false,
            None => self.auto,
        }
    }

    /// The edits that switch auto-download on for tracks added from now on:
    /// every track of `catalog` the plan doesn't want already is excluded, so
    /// nothing more downloads until the library grows.
    ///
    /// This is the rule for a removed track too: auto-download tries a track
    /// once, when it is added. One that is off the device stays off until it
    /// is pinned, or everything is downloaded.
    pub fn switch_on_for_new_tracks<'a>(
        &self,
        catalog: impl IntoIterator<Item = &'a str>,
        at_ms: EditTimeMs,
    ) -> Vec<PlanEdit> {
        let track_ids = catalog
            .into_iter()
            .filter(|id| !self.wants(id))
            .map(str::to_owned)
            .collect();
        vec![
            PlanEdit::Exclude { track_ids, at_ms },
            PlanEdit::SwitchOn {
                clear_exclusions: false,
                at_ms,
            },
        ]
    }

    fn set_override(&mut self, track_id: &str, state: OverrideState, at_ms: EditTimeMs) {
        if let Some(current) = self.tracks.get(track_id) {
            let wins = at_ms > current.at_ms
                || (at_ms == current.at_ms && state == OverrideState::Excluded);
            if !wins {
                return;
            }
        }
        self.tracks
            .insert(track_id.to_owned(), TrackOverride { state, at_ms });
    }
}

/// The tracks `plan` wants, out of `catalog`: the ids of every track the
/// catalog holds now. Deleted (tombstoned) tracks are not in the catalog, so
/// they are never wanted, even when pinned.
///
/// With auto off, only pinned tracks are wanted. With auto on, every track is
/// wanted except excluded ones.
pub fn wanted_set<'a>(
    plan: &DownloadPlan,
    catalog: impl IntoIterator<Item = &'a str>,
) -> BTreeSet<&'a str> {
    catalog.into_iter().filter(|id| plan.wants(id)).collect()
}

/// One track a device holds: stored and verified, at this audio version.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HeldTrack {
    pub track_id: String,
    pub audio_version: String,
}

/// The tracks a device holds, by id. Only the device writes it; the host
/// keeps the copy the device reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldSet {
    tracks: BTreeMap<String, String>,
}

/// Hashed before the entries by [`HeldSet::hash`], so the hash can't be taken
/// for any other kind of hash.
pub const HELD_SET_HASH_CONTEXT: &[u8] = b"spiral held set v1\0";

impl HeldSet {
    pub fn new() -> HeldSet {
        HeldSet::default()
    }

    /// Records that the device holds `track_id` at `audio_version`, replacing
    /// any version it held before.
    pub fn insert(&mut self, track_id: impl Into<String>, audio_version: impl Into<String>) {
        self.tracks.insert(track_id.into(), audio_version.into());
    }

    /// Records that the device no longer holds `track_id`. True if it did.
    pub fn remove(&mut self, track_id: &str) -> bool {
        self.tracks.remove(track_id).is_some()
    }

    /// The audio version the device holds `track_id` at.
    pub fn audio_version(&self, track_id: &str) -> Option<&str> {
        self.tracks.get(track_id).map(String::as_str)
    }

    pub fn contains(&self, track_id: &str) -> bool {
        self.tracks.contains_key(track_id)
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// Held track ids, in byte order.
    pub fn track_ids(&self) -> impl Iterator<Item = &str> {
        self.tracks.keys().map(String::as_str)
    }

    /// Held tracks, by id in byte order.
    pub fn iter(&self) -> impl Iterator<Item = HeldTrack> + '_ {
        self.tracks.iter().map(|(id, v)| HeldTrack {
            track_id: id.clone(),
            audio_version: v.clone(),
        })
    }

    /// Applies a delta: its removals first, then its additions. The delta's
    /// `hash` is not checked here; compare it with [`HeldSet::hash`] after.
    pub fn apply_delta(&mut self, delta: &HeldDelta) {
        for id in &delta.removed {
            self.remove(id);
        }
        for t in &delta.added {
            self.insert(t.track_id.clone(), t.audio_version.clone());
        }
    }

    /// The whole set, for a full inventory.
    pub fn to_inventory(&self) -> HeldInventory {
        HeldInventory {
            held: self.iter().collect(),
        }
    }

    /// A hash of the whole set, so host and device can check they agree
    /// without sending it. Lowercase hex of the SHA-256 of:
    ///
    /// - [`HELD_SET_HASH_CONTEXT`] (`spiral held set v1` and a 0 byte), then
    /// - for each held track, in ascending byte order of its UTF-8 track id:
    ///   the id's length in bytes as a big-endian `u32`, the id's UTF-8
    ///   bytes, the audio version's length in bytes as a big-endian `u32`,
    ///   and the audio version's UTF-8 bytes.
    ///
    /// Ids are unique in a set, so the order is total. The empty set hashes
    /// the context alone.
    pub fn hash(&self) -> String {
        let mut h = Sha256::new();
        h.update(HELD_SET_HASH_CONTEXT);
        for (id, version) in &self.tracks {
            for part in [id, version] {
                let len = u32::try_from(part.len()).expect("held set entries are under 4 GiB");
                h.update(len.to_be_bytes());
                h.update(part.as_bytes());
            }
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl FromIterator<HeldTrack> for HeldSet {
    /// Builds a set from tracks. A track listed twice keeps its last version.
    fn from_iter<I: IntoIterator<Item = HeldTrack>>(iter: I) -> HeldSet {
        let mut set = HeldSet::new();
        for t in iter {
            set.insert(t.track_id, t.audio_version);
        }
        set
    }
}

/// What a device stored and deleted since its last report, and the hash of
/// its whole held set once they are applied ([`HeldSet::hash`]). An empty
/// delta just checks that host and device agree.
///
/// A track in `added` that the host already has is held at the new version
/// (replaced audio). Removals apply before additions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldDelta {
    pub added: Vec<HeldTrack>,
    pub removed: Vec<String>,
    pub hash: String,
}

/// Every track a device holds, replacing what the host has for it. Sent when
/// the host answers a delta with [`HeldReportResponse::InventoryNeeded`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldInventory {
    pub held: Vec<HeldTrack>,
}

impl HeldInventory {
    pub fn into_set(self) -> HeldSet {
        self.held.into_iter().collect()
    }
}

/// The body of `PUT /v1/devices/self/downloads`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HeldReport {
    Delta(HeldDelta),
    Inventory(HeldInventory),
}

/// The host's answer to a [`HeldReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HeldReportResponse {
    /// The host's copy matches the device's set.
    Ok,
    /// After the delta the host's copy hashes differently: send a full
    /// [`HeldInventory`].
    InventoryNeeded,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(entries: &[(&str, &str)]) -> HeldSet {
        entries
            .iter()
            .map(|(id, v)| HeldTrack {
                track_id: (*id).into(),
                audio_version: (*v).into(),
            })
            .collect()
    }

    #[test]
    fn the_held_set_hash_ignores_insert_order() {
        let a = held(&[("x", "1"), ("y", "2")]);
        let b = held(&[("y", "2"), ("x", "1")]);
        assert_eq!(a.hash(), b.hash());
        assert_ne!(a.hash(), held(&[("x", "1"), ("y", "3")]).hash());
        // Length prefixes keep entries from running together.
        assert_ne!(held(&[("ab", "c")]).hash(), held(&[("a", "bc")]).hash());
    }

    #[test]
    fn switching_on_for_new_tracks_leaves_the_library_as_it_is() {
        let held = HeldSet::new();
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        let mut plan = DownloadPlan::default();
        plan.apply_all(
            &[
                PlanEdit::Pin {
                    track_ids: ids(&["sent"]),
                    at_ms: 1,
                },
                PlanEdit::Exclude {
                    track_ids: ids(&["removed"]),
                    at_ms: 2,
                },
            ],
            &held,
        );
        let catalog = ["sent", "removed", "never sent"];
        let edits = plan.switch_on_for_new_tracks(catalog, 3);
        plan.apply_all(&edits, &held);

        assert!(plan.auto);
        assert!(plan.wants("sent"));
        assert!(!plan.wants("removed"));
        assert!(!plan.wants("never sent"));
        assert!(plan.wants("added later"));

        // "Download everything" brings the rest, removed tracks too.
        plan.apply(
            &PlanEdit::SwitchOn {
                clear_exclusions: true,
                at_ms: 4,
            },
            &held,
        );
        assert!(catalog.iter().all(|id| plan.wants(id)));
        // And a track removed after that stays off.
        plan.apply(
            &PlanEdit::Exclude {
                track_ids: ids(&["sent"]),
                at_ms: 5,
            },
            &held,
        );
        assert!(!plan.wants("sent"));
    }

    #[test]
    fn a_delta_removes_before_it_adds() {
        let mut set = held(&[("a", "1")]);
        set.apply_delta(&HeldDelta {
            added: vec![HeldTrack {
                track_id: "a".into(),
                audio_version: "2".into(),
            }],
            removed: vec!["a".into()],
            hash: String::new(),
        });
        assert_eq!(set.audio_version("a"), Some("2"));
    }
}
