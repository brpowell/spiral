//! Offline downloads in the [`DeviceStore`]: each device's
//! [`DownloadPlan`], edited by the device and by the host, and the
//! [`HeldSet`] the device reports.
//!
//! Every method blocks on SQLite: from async code, call them on a blocking
//! thread. Each returns `None` for a device the store doesn't have.

use crate::devices::{now_ms, DeviceStore, DeviceStoreError};
use rusqlite::{params, Connection, OptionalExtension};
use spiral_sync::{
    DownloadPlan, EditTimeMs, HeldReport, HeldReportResponse, HeldSet, OverrideState, PlanEdit,
    TrackOverride,
};
use tokio::sync::watch;

impl DeviceStore {
    /// The device's download plan: the default (auto off, no overrides) until
    /// it is first edited.
    pub fn download_plan(&self, device_id: &str) -> Result<Option<DownloadPlan>, DeviceStoreError> {
        let conn = self.conn();
        if !device_exists(&conn, device_id)? {
            return Ok(None);
        }
        Ok(Some(load_plan(&conn, device_id)?))
    }

    /// The held set the device last reported: empty until it reports.
    pub fn held_set(&self, device_id: &str) -> Result<Option<HeldSet>, DeviceStoreError> {
        let conn = self.conn();
        if !device_exists(&conn, device_id)? {
            return Ok(None);
        }
        Ok(Some(load_held(&conn, device_id)?))
    }

    /// Applies the device's own edits (`PATCH /v1/devices/self/downloads/plan`)
    /// in order, and returns the whole plan after them.
    ///
    /// An edit time ahead of `now_ms` (the host's clock) is clamped to it, so
    /// a device with a fast clock can't make its edits unbeatable.
    /// [`SwitchOffChoice::Keep`](spiral_sync::SwitchOffChoice::Keep) pins the
    /// held set stored here, as the device last reported it.
    pub fn edit_download_plan(
        &self,
        device_id: &str,
        edits: &[PlanEdit],
        now_ms: EditTimeMs,
    ) -> Result<Option<DownloadPlan>, DeviceStoreError> {
        let edits: Vec<PlanEdit> = edits
            .iter()
            .map(|edit| with_at_ms(edit, edit.at_ms().min(now_ms)))
            .collect();
        Ok(self.apply_edits(device_id, &edits)?.map(|(plan, _)| plan))
    }

    /// Applies the host's own edits (its device page) in order, each stamped
    /// with the host's clock now whatever `at_ms` it carries, and returns the
    /// whole plan after them. The device is told on its live channel, if it has
    /// one open, and otherwise fetches it on its next sync.
    pub fn edit_download_plan_as_host(
        &self,
        device_id: &str,
        edits: &[PlanEdit],
    ) -> Result<Option<DownloadPlan>, DeviceStoreError> {
        let now = now_ms();
        let edits: Vec<PlanEdit> = edits.iter().map(|edit| with_at_ms(edit, now)).collect();
        Ok(self.apply_edits(device_id, &edits)?.map(|(plan, changed)| {
            if changed {
                self.plan_edits.send_modify(|edits| {
                    *edits.entry(device_id.to_owned()).or_default() += 1;
                });
            }
            plan
        }))
    }

    /// Takes a device's report of what it holds (`PUT /v1/devices/self/downloads`).
    ///
    /// A delta is applied to the stored set and the result hashed: if the
    /// hash matches the delta's, it is stored and the answer is
    /// [`Ok`](HeldReportResponse::Ok); if not, nothing changes and the answer
    /// is [`InventoryNeeded`](HeldReportResponse::InventoryNeeded). An
    /// inventory replaces the stored set.
    pub fn report_held(
        &self,
        device_id: &str,
        report: &HeldReport,
    ) -> Result<Option<HeldReportResponse>, DeviceStoreError> {
        let conn = self.conn();
        if !device_exists(&conn, device_id)? {
            return Ok(None);
        }
        let tx = conn.unchecked_transaction()?;
        let changed = match report {
            HeldReport::Delta(delta) => {
                let mut held = load_held(&tx, device_id)?;
                let before = held.clone();
                held.apply_delta(delta);
                if held.hash() != delta.hash {
                    return Ok(Some(HeldReportResponse::InventoryNeeded));
                }
                for id in &delta.removed {
                    if !held.contains(id) {
                        tx.execute(
                            "DELETE FROM held_tracks WHERE device_id = ?1 AND track_id = ?2",
                            params![device_id, id],
                        )?;
                    }
                }
                let mut insert = tx.prepare_cached(
                    "INSERT OR REPLACE INTO held_tracks (device_id, track_id, audio_version) \
                     VALUES (?1, ?2, ?3)",
                )?;
                for track in &delta.added {
                    insert.execute(params![device_id, track.track_id, track.audio_version])?;
                }
                drop(insert);
                held != before
            }
            HeldReport::Inventory(inventory) => {
                let held: HeldSet = inventory.held.iter().cloned().collect();
                let before = load_held(&tx, device_id)?;
                if held != before {
                    tx.execute("DELETE FROM held_tracks WHERE device_id = ?1", [device_id])?;
                    let mut insert = tx.prepare_cached(
                        "INSERT INTO held_tracks (device_id, track_id, audio_version) \
                         VALUES (?1, ?2, ?3)",
                    )?;
                    for track in held.iter() {
                        insert.execute(params![device_id, track.track_id, track.audio_version])?;
                    }
                }
                held != before
            }
        };
        tx.commit()?;
        drop(conn);
        if changed {
            self.downloads_changed();
        }
        Ok(Some(HeldReportResponse::Ok))
    }

    /// A count bumped after every change to any device's download plan or
    /// held set, whoever made it. A device page reloads when it changes.
    /// A revoke counts only for [`subscribe`](Self::subscribe).
    pub fn subscribe_downloads(&self) -> watch::Receiver<u64> {
        self.download_changes.subscribe()
    }

    fn downloads_changed(&self) {
        self.download_changes
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// The plan after `edits`, and whether they changed it.
    fn apply_edits(
        &self,
        device_id: &str,
        edits: &[PlanEdit],
    ) -> Result<Option<(DownloadPlan, bool)>, DeviceStoreError> {
        let conn = self.conn();
        if !device_exists(&conn, device_id)? {
            return Ok(None);
        }
        let tx = conn.unchecked_transaction()?;
        let before = load_plan(&tx, device_id)?;
        let held = load_held(&tx, device_id)?;
        let mut plan = before.clone();
        plan.apply_all(edits, &held);
        if plan != before {
            write_plan(&tx, device_id, &before, &plan)?;
        }
        tx.commit()?;
        drop(conn);
        let changed = plan != before;
        if changed {
            self.downloads_changed();
        }
        Ok(Some((plan, changed)))
    }
}

/// A strong `ETag` for a plan: a SHA-256 of its JSON, cut to 128 bits.
/// Equal plans always get the same tag.
pub fn plan_etag(plan: &DownloadPlan) -> String {
    let json = serde_json::to_vec(plan).expect("a plan serializes");
    let digest = ring::digest::digest(&ring::digest::SHA256, &json);
    let hex: String = digest.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("\"{hex}\"")
}

fn with_at_ms(edit: &PlanEdit, at: EditTimeMs) -> PlanEdit {
    let mut edit = edit.clone();
    match &mut edit {
        PlanEdit::Pin { at_ms, .. }
        | PlanEdit::Exclude { at_ms, .. }
        | PlanEdit::SwitchOn { at_ms, .. }
        | PlanEdit::SwitchOff { at_ms, .. } => *at_ms = at,
    }
    edit
}

fn device_exists(conn: &Connection, device_id: &str) -> Result<bool, DeviceStoreError> {
    Ok(conn
        .query_row("SELECT 1 FROM devices WHERE id = ?1", [device_id], |_| {
            Ok(())
        })
        .optional()?
        .is_some())
}

fn state_name(state: OverrideState) -> &'static str {
    match state {
        OverrideState::Pinned => "pinned",
        OverrideState::Excluded => "excluded",
    }
}

fn load_plan(conn: &Connection, device_id: &str) -> Result<DownloadPlan, DeviceStoreError> {
    let mut plan = conn
        .query_row(
            "SELECT auto, auto_at_ms, pins_cleared_at_ms, exclusions_cleared_at_ms \
             FROM download_plans WHERE device_id = ?1",
            [device_id],
            |row| {
                Ok(DownloadPlan {
                    auto: row.get(0)?,
                    auto_at_ms: row.get(1)?,
                    pins_cleared_at_ms: row.get(2)?,
                    exclusions_cleared_at_ms: row.get(3)?,
                    tracks: Default::default(),
                })
            },
        )
        .optional()?
        .unwrap_or_default();
    let mut statement =
        conn.prepare_cached("SELECT track_id, state, at_ms FROM plan_tracks WHERE device_id = ?1")?;
    let rows = statement.query_map([device_id], |row| {
        let state = match row.get_ref(1)?.as_str()? {
            "pinned" => OverrideState::Pinned,
            _ => OverrideState::Excluded,
        };
        Ok((
            row.get::<_, String>(0)?,
            TrackOverride {
                state,
                at_ms: row.get(2)?,
            },
        ))
    })?;
    for row in rows {
        let (id, entry) = row?;
        plan.tracks.insert(id, entry);
    }
    Ok(plan)
}

/// Writes what changed from `before` to `after`. Edits never remove an
/// override entry, so only new and changed ones are written.
fn write_plan(
    conn: &Connection,
    device_id: &str,
    before: &DownloadPlan,
    after: &DownloadPlan,
) -> Result<(), DeviceStoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO download_plans \
         (device_id, auto, auto_at_ms, pins_cleared_at_ms, exclusions_cleared_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            device_id,
            after.auto,
            after.auto_at_ms,
            after.pins_cleared_at_ms,
            after.exclusions_cleared_at_ms
        ],
    )?;
    let mut insert = conn.prepare_cached(
        "INSERT OR REPLACE INTO plan_tracks (device_id, track_id, state, at_ms) \
         VALUES (?1, ?2, ?3, ?4)",
    )?;
    for (id, entry) in &after.tracks {
        if before.tracks.get(id) != Some(entry) {
            insert.execute(params![device_id, id, state_name(entry.state), entry.at_ms])?;
        }
    }
    Ok(())
}

fn load_held(conn: &Connection, device_id: &str) -> Result<HeldSet, DeviceStoreError> {
    let mut statement = conn
        .prepare_cached("SELECT track_id, audio_version FROM held_tracks WHERE device_id = ?1")?;
    let rows = statement.query_map([device_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut held = HeldSet::new();
    for row in rows {
        let (id, version) = row?;
        held.insert(id, version);
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spiral_sync::{DeviceInstallId, HeldDelta, HeldInventory, HeldTrack, SwitchOffChoice};

    fn track(id: &str, version: &str) -> HeldTrack {
        HeldTrack {
            track_id: id.into(),
            audio_version: version.into(),
        }
    }

    fn inventory(tracks: &[(&str, &str)]) -> HeldReport {
        HeldReport::Inventory(HeldInventory {
            held: tracks.iter().map(|(id, v)| track(id, v)).collect(),
        })
    }

    fn set(tracks: &[(&str, &str)]) -> HeldSet {
        tracks.iter().map(|(id, v)| track(id, v)).collect()
    }

    fn pin(ids: &[&str], at_ms: i64) -> PlanEdit {
        PlanEdit::Pin {
            track_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            at_ms,
        }
    }

    #[test]
    fn an_unknown_device_has_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        assert_eq!(store.download_plan("nobody").unwrap(), None);
        assert_eq!(store.held_set("nobody").unwrap(), None);
        assert_eq!(store.edit_download_plan("nobody", &[], 1).unwrap(), None);
        assert_eq!(store.report_held("nobody", &inventory(&[])).unwrap(), None);
        // Nothing was written for it either.
        let rows: i64 = store
            .conn()
            .query_row("SELECT count(*) FROM download_plans", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn a_plan_is_stored_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let id = store.issue("Phone", None).unwrap().device.id;
        assert_eq!(
            store.download_plan(&id).unwrap(),
            Some(DownloadPlan::default())
        );

        let edits = [
            PlanEdit::SwitchOn {
                clear_exclusions: false,
                at_ms: 10,
            },
            pin(&["a", "b"], 11),
            PlanEdit::Exclude {
                track_ids: vec!["b".into()],
                at_ms: 12,
            },
        ];
        let plan = store
            .edit_download_plan(&id, &edits, 1_000)
            .unwrap()
            .unwrap();
        let mut expected = DownloadPlan::default();
        expected.apply_all(&edits, &HeldSet::new());
        assert_eq!(plan, expected);

        drop(store);
        let store = DeviceStore::open(dir.path()).unwrap();
        assert_eq!(store.download_plan(&id).unwrap(), Some(expected));
    }

    #[test]
    fn device_edit_times_are_clamped_to_the_host_clock() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let id = store.issue("Phone", None).unwrap().device.id;
        let plan = store
            .edit_download_plan(&id, &[pin(&["a"], 5_000)], 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(plan.tracks["a"].at_ms, 1_000);
        // So a host edit a moment later beats it, as it should.
        let plan = store
            .edit_download_plan(
                &id,
                &[PlanEdit::Exclude {
                    track_ids: vec!["a".into()],
                    at_ms: 1_001,
                }],
                1_001,
            )
            .unwrap()
            .unwrap();
        assert!(!plan.wants("a"));
    }

    #[test]
    fn host_edits_are_stamped_with_the_host_clock() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let id = store.issue("Phone", None).unwrap().device.id;
        let before = now_ms();
        let plan = store
            .edit_download_plan_as_host(&id, &[pin(&["a"], 0), pin(&["b"], i64::MAX)])
            .unwrap()
            .unwrap();
        let after = now_ms();
        for track in ["a", "b"] {
            let at = plan.tracks[track].at_ms;
            assert!((before..=after).contains(&at), "{track}: {at}");
        }
    }

    #[test]
    fn switching_off_with_keep_pins_the_stored_held_set() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let id = store.issue("Phone", None).unwrap().device.id;
        store
            .edit_download_plan(
                &id,
                &[PlanEdit::SwitchOn {
                    clear_exclusions: false,
                    at_ms: 1,
                }],
                10,
            )
            .unwrap();
        store
            .report_held(&id, &inventory(&[("a", "1"), ("b", "1")]))
            .unwrap();
        let plan = store
            .edit_download_plan(
                &id,
                &[PlanEdit::SwitchOff {
                    downloaded: SwitchOffChoice::Keep,
                    at_ms: 5,
                }],
                10,
            )
            .unwrap()
            .unwrap();
        assert!(!plan.auto);
        assert!(plan.wants("a") && plan.wants("b"));
        assert!(!plan.wants("c"));
    }

    #[test]
    fn a_delta_is_kept_only_when_its_hash_matches() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let id = store.issue("Phone", None).unwrap().device.id;
        let mut changes = store.subscribe_downloads();
        changes.mark_unchanged();
        assert_eq!(
            store
                .report_held(&id, &inventory(&[("a", "1"), ("b", "1")]))
                .unwrap(),
            Some(HeldReportResponse::Ok)
        );
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();

        let good = HeldDelta {
            added: vec![track("c", "1"), track("a", "2")],
            removed: vec!["b".into()],
            hash: set(&[("a", "2"), ("c", "1")]).hash(),
        };
        assert_eq!(
            store.report_held(&id, &HeldReport::Delta(good)).unwrap(),
            Some(HeldReportResponse::Ok)
        );
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        assert_eq!(
            store.held_set(&id).unwrap(),
            Some(set(&[("a", "2"), ("c", "1")]))
        );

        // The device thinks it still holds b: the hashes differ.
        let bad = HeldDelta {
            added: vec![track("d", "1")],
            removed: vec![],
            hash: set(&[("a", "2"), ("b", "1"), ("c", "1"), ("d", "1")]).hash(),
        };
        assert_eq!(
            store.report_held(&id, &HeldReport::Delta(bad)).unwrap(),
            Some(HeldReportResponse::InventoryNeeded)
        );
        assert!(!changes.has_changed().unwrap());
        assert_eq!(
            store.held_set(&id).unwrap(),
            Some(set(&[("a", "2"), ("c", "1")])),
            "left unchanged"
        );

        // An empty delta checks agreement.
        let check = HeldDelta {
            added: vec![],
            removed: vec![],
            hash: set(&[("a", "2"), ("c", "1")]).hash(),
        };
        assert_eq!(
            store.report_held(&id, &HeldReport::Delta(check)).unwrap(),
            Some(HeldReportResponse::Ok)
        );
        assert!(!changes.has_changed().unwrap());

        // An inventory replaces the set.
        store.report_held(&id, &inventory(&[("z", "9")])).unwrap();
        assert_eq!(store.held_set(&id).unwrap(), Some(set(&[("z", "9")])));
    }

    #[test]
    fn a_revoke_deletes_the_plan_and_held_set() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let phone = store.issue("Phone", None).unwrap().device.id;
        let tablet = store.issue("Tablet", None).unwrap().device.id;
        for id in [&phone, &tablet] {
            store.edit_download_plan(id, &[pin(&["a"], 1)], 10).unwrap();
            store.report_held(id, &inventory(&[("a", "1")])).unwrap();
        }
        assert!(store.revoke(&phone).unwrap());
        let count = |table: &str| -> i64 {
            store
                .conn()
                .query_row(
                    &format!("SELECT count(*) FROM {table} WHERE device_id = ?1"),
                    [&phone],
                    |r| r.get(0),
                )
                .unwrap()
        };
        for table in ["download_plans", "plan_tracks", "held_tracks"] {
            assert_eq!(count(table), 0, "{table}");
        }
        // The other device keeps its own.
        assert!(store.download_plan(&tablet).unwrap().unwrap().wants("a"));
        assert_eq!(store.held_set(&tablet).unwrap(), Some(set(&[("a", "1")])));
    }

    #[test]
    fn pairing_again_keeps_the_plan_and_held_set() {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::open(dir.path()).unwrap();
        let install = DeviceInstallId::new("phone-1").unwrap();
        let first = store.issue("Phone", Some(&install)).unwrap();
        let id = first.device.id;
        // Auto off, with pins: an empty plan would delete every file.
        store
            .edit_download_plan(&id, &[pin(&["a", "b"], 1)], 10)
            .unwrap();
        store
            .report_held(&id, &inventory(&[("a", "1"), ("b", "1")]))
            .unwrap();
        store.store_hello(&id, true, Some(5), Some(9)).unwrap();
        let plan = store.download_plan(&id).unwrap().unwrap();

        let again = store.issue("Phone", Some(&install)).unwrap();
        assert!(again.replaced);
        assert_eq!(again.device.id, id);
        assert_eq!(store.download_plan(&id).unwrap(), Some(plan));
        assert_eq!(
            store.held_set(&id).unwrap(),
            Some(set(&[("a", "1"), ("b", "1")]))
        );
        // What it supports comes from its next hello.
        let listed = &store.list().unwrap()[0];
        assert!(!listed.supports_downloads);
        assert_eq!(listed.free_bytes, None);
        assert_eq!(listed.total_bytes, None);
    }

    #[test]
    fn the_etag_follows_the_plan() {
        let a = DownloadPlan::default();
        let mut b = a.clone();
        b.apply(&pin(&["x"], 1), &HeldSet::new());
        assert_eq!(plan_etag(&a), plan_etag(&a.clone()));
        assert_ne!(plan_etag(&a), plan_etag(&b));
        assert!(plan_etag(&a).starts_with('"') && plan_etag(&a).len() == 34);
    }
}
