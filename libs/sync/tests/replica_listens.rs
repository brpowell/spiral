//! One listening history between a host and its phones: recording offline,
//! sending, reading back, and everyone ending up with the same.

use rusqlite::{params, Connection};
use spiral_listening::{format_time_ms, play_stats, popularity, PopularityParams};
use spiral_sync::host_db::{read_changes, read_snapshot};
use spiral_sync::host_listens::{
    merge_listens, read_listens, read_listens_page, refresh_counters, upsert_device,
    ListeningDevice, Merged,
};
use spiral_sync::replica::listens::{ListensOutcome, LocalListen};
use spiral_sync::replica::Replica;
use spiral_sync::{LibraryId, ListenRecord, ListenUploadResponse, ListensPage};
use std::collections::BTreeMap;
use std::path::PathBuf;
use tempfile::TempDir;

const SCHEMA: &str = include_str!("fixtures/host_schema.sql");
const LIBRARY: &str = "018d0000-0000-7000-8000-00000000f1f0";
const OTHER_LIBRARY: &str = "018d0000-0000-7000-8000-00000000f1f1";
const TRACKS: [&str; 3] = [
    "018d0000-0000-7000-8000-00000000000a",
    "018d0000-0000-7000-8000-00000000000b",
    "018d0000-0000-7000-8000-00000000000c",
];
/// 2026-07-20T00:00:00Z.
const NOW: i64 = 1_784_505_600_000;
const HOUR: i64 = 3_600_000;

struct Host {
    conn: Connection,
    computer: String,
    recording: bool,
    page_listens: usize,
    plays: u32,
}

impl Host {
    fn new() -> Host {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, name, root_path, created_at) VALUES (1, 'M', '/m', 'now');",
        )
        .unwrap();
        for track in TRACKS {
            conn.execute(
                "INSERT INTO tracks (id, title, source_id, rel_path, date_added)
                 VALUES (?1, ?1, 1, ?1, 'now')",
                [track],
            )
            .unwrap();
        }
        let computer = upsert_device(&conn, &device("computer")).unwrap();
        Host {
            conn,
            computer,
            recording: true,
            page_listens: 2,
            plays: 0,
        }
    }

    fn play(&mut self, track: &str, ended_at_ms: i64, seconds: f64) {
        self.plays += 1;
        self.conn
            .execute(
                "INSERT INTO listen_events (id, track_id, started_at, ended_at, listened_seconds,
                     library_listened_seconds, skin_listened_seconds, track_duration_seconds,
                     completion, source, ui_mode, device_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, 0, 200, ?6, 'library', 'library', ?7)",
                params![
                    format!("018d0000-0000-7000-9000-{:012x}", self.plays),
                    track,
                    format_time_ms(ended_at_ms - 200_000),
                    format_time_ms(ended_at_ms),
                    seconds,
                    completion(seconds),
                    self.computer
                ],
            )
            .unwrap();
        refresh_counters(&self.conn, track).unwrap();
    }

    /// Clears the history as the desktop does.
    fn clear(&self) {
        self.conn
            .execute_batch(
                "DELETE FROM listen_events;
                 UPDATE tracks SET play_count = 0, last_played_at = NULL;
                 UPDATE library_meta SET listen_epoch = listen_epoch || '+';",
            )
            .unwrap();
    }

    fn history(&self) -> Vec<ListenRecord> {
        let page = read_listens_page(&self.conn, &Default::default(), true, 100_000).unwrap();
        let mut listens = page.listens;
        listens.sort_by(|a, b| a.id.cmp(&b.id));
        listens
    }
}

fn device(name: &str) -> ListeningDevice {
    ListeningDevice {
        install_id: format!("install-{name}"),
        kind: if name == "computer" { name } else { "phone" }.into(),
        name: name.into(),
    }
}

fn completion(seconds: f64) -> &'static str {
    if seconds > 170.0 {
        "natural_end"
    } else {
        "skipped"
    }
}

fn listen(track: &str, ended_at_ms: i64, seconds: f64) -> LocalListen {
    LocalListen {
        track_id: track.into(),
        started_at_ms: ended_at_ms - 200_000,
        ended_at_ms,
        listened_seconds: seconds,
        track_duration_seconds: Some(200.0),
    }
}

struct Phone {
    name: &'static str,
    dir: TempDir,
    replica: Replica,
}

impl Phone {
    /// Paired, with the catalog.
    fn new(name: &'static str, host: &Host) -> Phone {
        let dir = tempfile::tempdir().unwrap();
        let replica = open(&dir, "1.db");
        let mut phone = Phone { name, dir, replica };
        phone.sync_catalog(host);
        phone
    }

    /// Pairs again: a new replica, the old one deleted.
    fn pair_again(&mut self) {
        let old = self.path("1.db");
        self.replica = open(&self.dir, "2.db");
        std::fs::remove_file(old).unwrap();
    }

    /// The app is killed and opened again.
    fn restart(&mut self) {
        self.replica = open(&self.dir, "1.db");
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    fn sync_catalog(&mut self, host: &Host) {
        match self.replica.cursor().unwrap() {
            Some(cursor) => {
                let changes = read_changes(&host.conn, &cursor).unwrap();
                self.replica.apply_changes_response(&changes).unwrap();
            }
            None => {
                let snapshot = read_snapshot(&host.conn).unwrap();
                self.replica.apply_snapshot(&snapshot).unwrap();
            }
        }
    }

    fn play(&mut self, track: &str, ended_at_ms: i64, seconds: f64) {
        assert!(self
            .replica
            .record_listen(&listen(track, ended_at_ms, seconds), completion(seconds))
            .unwrap());
    }

    /// Sends one upload. `answered` is whether the answer arrives.
    fn send(&mut self, host: &Host, answered: bool) -> bool {
        let Some(pending) = self.replica.pending_listens().unwrap() else {
            return false;
        };
        if host.recording {
            let merged =
                merge_listens(&host.conn, &device(self.name), &pending.upload, NOW).unwrap();
            assert!(matches!(merged, Merged::Tracks(_)));
        }
        if answered {
            let response = ListenUploadResponse {
                recording: host.recording,
            };
            self.replica
                .listens_uploaded(&pending.upload, &response)
                .unwrap();
        }
        true
    }

    fn fetch(&self, host: &Host) -> ListensPage {
        let query = self.replica.listens_query().unwrap();
        read_listens_page(&host.conn, &query, host.recording, host.page_listens).unwrap()
    }

    /// Reads one page. Returns whether there are more.
    fn read(&mut self, host: &Host) -> bool {
        match self.replica.apply_listens_page(&self.fetch(host)).unwrap() {
            ListensOutcome::Applied { more, .. } => more,
            ListensOutcome::OtherLibrary => panic!("other library"),
        }
    }

    fn sync(&mut self, host: &Host) {
        self.sync_catalog(host);
        while self.send(host, true) {}
        while self.read(host) {}
    }

    fn ids(&self) -> Vec<String> {
        let listens = self.replica.listens().unwrap();
        listens.into_iter().map(|l| l.id).collect()
    }
}

fn open(dir: &TempDir, file: &str) -> Replica {
    Replica::open_with_unsent(dir.path().join(file), dir.path().join("unsent.db")).unwrap()
}

/// Milliseconds listened per device name.
fn listened(listens: &[ListenRecord], names: &BTreeMap<String, String>) -> BTreeMap<String, i64> {
    let mut by_device = BTreeMap::new();
    for l in listens {
        let name = names[l.device_id.as_ref().expect("a device")].clone();
        *by_device.entry(name).or_default() += (l.listened_seconds * 1000.0) as i64;
    }
    by_device
}

/// The phone holds the host's history and works out the same from it.
fn assert_same(host: &Host, phone: &Phone) {
    let history = host.history();
    assert_eq!(phone.replica.listens().unwrap(), history, "{}", phone.name);

    let on_host = read_listens(&host.conn, None).unwrap();
    assert_eq!(phone.replica.play_stats().unwrap(), play_stats(&on_host));
    for (track, stats) in phone.replica.play_stats().unwrap() {
        let counters: (u32, String) = host
            .conn
            .query_row(
                "SELECT play_count, last_played_at FROM tracks WHERE id = ?1",
                [&track],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let last = format_time_ms(stats.last_played_at_ms).unwrap();
        assert_eq!(counters, (stats.play_count, last));
    }

    let params = PopularityParams::default();
    let mut scores = popularity(on_host, NOW, &params);
    scores.retain(|_, score| *score > 0.0);
    assert_eq!(phone.replica.popularity(NOW, &params).unwrap(), scores);

    let names = phone.replica.listen_devices().unwrap();
    let names = names.into_iter().map(|d| (d.id, d.name)).collect();
    assert_eq!(
        listened(&phone.replica.listens().unwrap(), &names),
        listened(&history, &names)
    );
}

/// xorshift, so a failing seed can be run again.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

#[test]
fn everyone_ends_up_with_the_same_history() {
    for seed in 1..=150 {
        let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
        let mut host = Host::new();
        let mut phones = [Phone::new("iPhone", &host), Phone::new("iPad", &host)];
        let mut expected: BTreeMap<&str, i64> = BTreeMap::new();

        for step in 0..60 {
            let who = random.below(3) as usize;
            let track = TRACKS[random.below(3) as usize];
            let ended = NOW - random.below(60 * 24) as i64 * HOUR - step;
            let seconds = [3.0, 40.5, 120.0, 200.0][random.below(4) as usize];
            if who == 2 {
                host.play(track, ended, seconds);
                *expected.entry("computer").or_default() += (seconds * 1000.0) as i64;
                continue;
            }
            let phone = &mut phones[who];
            match random.below(8) {
                // Away from the host, most of the time.
                0..=3 => {
                    phone.play(track, ended, seconds);
                    *expected.entry(phone.name).or_default() += (seconds * 1000.0) as i64;
                }
                // The host gets them, the phone doesn't hear so.
                4 => {
                    phone.send(&host, false);
                }
                5 => {
                    phone.send(&host, true);
                }
                // One page, and the connection drops.
                6 => {
                    phone.read(&host);
                }
                _ => phone.restart(),
            }
        }

        // Back together, in either order. The first hears the other's plays
        // the next time round.
        if random.below(2) == 0 {
            phones.reverse();
        }
        for phone in &mut phones {
            phone.sync(&host);
        }
        phones[0].sync(&host);

        for phone in &phones {
            assert_same(&host, phone);
            assert!(phone.replica.pending_listens().unwrap().is_none());
        }
        let names = phones[0].replica.listen_devices().unwrap();
        let names = names.into_iter().map(|d| (d.id, d.name)).collect();
        let heard = listened(&host.history(), &names);
        let heard: BTreeMap<&str, i64> = heard.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(heard, expected, "seed {seed}");
    }
}

#[test]
fn plays_count_before_they_are_sent() {
    let host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    phone.play(TRACKS[0], NOW - HOUR, 200.0);
    let stats = phone.replica.play_stats().unwrap();
    assert_eq!(stats[TRACKS[0]].play_count, 1);
    assert_eq!(stats[TRACKS[0]].last_played_at_ms, NOW - HOUR);

    // And once sent, before they are read back.
    phone.send(&host, true);
    assert_eq!(phone.replica.play_stats().unwrap(), stats);
    phone.sync(&host);
    assert_eq!(phone.replica.play_stats().unwrap(), stats);
}

#[test]
fn a_clear_on_the_host_reaches_the_phone_but_spares_its_unsent_plays() {
    let mut host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    for n in 0..5 {
        host.play(TRACKS[0], NOW - n * HOUR, 200.0);
    }
    phone.sync(&host);
    assert_eq!(phone.ids().len(), 5);

    phone.play(TRACKS[1], NOW, 200.0);
    host.clear();
    phone.sync(&host);
    assert_eq!(phone.ids().len(), 1);
    assert_same(&host, &phone);
}

#[test]
fn starting_over_shows_the_old_history_until_the_new_one_is_in() {
    let mut host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    for n in 0..5 {
        host.play(TRACKS[0], NOW - n * HOUR, 200.0);
    }
    phone.sync(&host);
    // A clear of the latest, keeping the rest.
    host.conn
        .execute_batch(
            "DELETE FROM listen_events WHERE id LIKE '%000001';
             UPDATE library_meta SET listen_epoch = 'epoch-2';",
        )
        .unwrap();
    refresh_counters(&host.conn, TRACKS[0]).unwrap();
    assert!(phone.read(&host));
    phone.restart();
    assert_eq!(phone.ids().len(), 5);
    while phone.read(&host) {}
    assert_same(&host, &phone);
}

#[test]
fn history_off_on_the_host_stops_the_phone_and_drops_what_it_kept() {
    let mut host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    phone.play(TRACKS[0], NOW, 200.0);
    host.recording = false;
    phone.sync(&host);
    assert!(phone.ids().is_empty());
    let heard = listen(TRACKS[0], NOW, 200.0);
    assert!(!phone.replica.record_listen(&heard, "natural_end").unwrap());
    phone.replica.checkpoint_listen(&heard).unwrap();
    assert!(!phone.replica.recover_open_listen().unwrap());

    host.recording = true;
    phone.sync(&host);
    phone.play(TRACKS[0], NOW, 200.0);
    phone.sync(&host);
    assert_eq!(phone.ids().len(), 1);
}

#[test]
fn unsent_plays_survive_pairing_again() {
    let host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    phone.play(TRACKS[0], NOW, 200.0);
    phone.pair_again();
    // Nothing to send until the library is known to be the same.
    assert!(phone.replica.pending_listens().unwrap().is_none());
    phone.sync(&host);
    assert_eq!(phone.ids().len(), 1);
    assert_same(&host, &phone);
}

#[test]
fn another_library_never_gets_the_plays_of_this_one() {
    let host = Host::new();
    let other = Host::new();
    other
        .conn
        .execute("UPDATE library_meta SET library_id = ?1", [OTHER_LIBRARY])
        .unwrap();
    let mut phone = Phone::new("iPhone", &host);
    phone.play(TRACKS[0], NOW, 200.0);
    phone.sync(&host);
    phone.play(TRACKS[0], NOW - HOUR, 200.0);

    // The host changed library between the catalog and the listens.
    let page = phone.fetch(&other);
    assert_eq!(
        phone.replica.apply_listens_page(&page).unwrap(),
        ListensOutcome::OtherLibrary
    );
    assert_eq!(phone.ids().len(), 2);

    let snapshot = read_snapshot(&other.conn).unwrap();
    phone.replica.apply_snapshot(&snapshot).unwrap();
    assert!(phone.ids().is_empty());
    phone.sync(&other);
    assert!(other.history().is_empty());

    // Back on the first one, they are still there to send.
    let snapshot = read_snapshot(&host.conn).unwrap();
    phone.replica.apply_snapshot(&snapshot).unwrap();
    assert_eq!(
        phone
            .replica
            .pending_listens()
            .unwrap()
            .unwrap()
            .upload
            .library_id,
        LibraryId::new(LIBRARY)
    );
    phone.sync(&host);
    assert_eq!(phone.ids().len(), 2);
    assert_same(&host, &phone);
}

#[test]
fn a_deleted_track_takes_its_plays_along() {
    let mut host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    host.play(TRACKS[0], NOW, 200.0);
    host.play(TRACKS[1], NOW, 200.0);
    phone.sync(&host);
    phone.play(TRACKS[0], NOW - HOUR, 200.0);
    host.conn
        .execute("DELETE FROM tracks WHERE id = ?1", [TRACKS[0]])
        .unwrap();
    phone.sync(&host);
    assert_eq!(phone.ids().len(), 1);
    assert_same(&host, &phone);
}

#[test]
fn a_killed_app_keeps_the_play_up_to_its_last_checkpoint() {
    let host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    for seconds in [30.0, 60.0] {
        let so_far = listen(TRACKS[0], NOW, seconds);
        phone.replica.checkpoint_listen(&so_far).unwrap();
    }
    phone.restart();
    assert!(phone.replica.recover_open_listen().unwrap());
    assert!(!phone.replica.recover_open_listen().unwrap());
    phone.sync(&host);
    let history = host.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].listened_seconds, 60.0);
    assert_eq!(history[0].completion, "interrupted");

    // Recorded properly, there is nothing left to recover.
    phone
        .replica
        .checkpoint_listen(&listen(TRACKS[0], NOW, 30.0))
        .unwrap();
    phone.play(TRACKS[0], NOW, 200.0);
    phone.restart();
    assert!(!phone.replica.recover_open_listen().unwrap());
}

#[test]
fn many_plays_go_in_several_uploads() {
    let host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    for n in 0..450 {
        phone.play(TRACKS[n % 3], NOW - n as i64 * HOUR, 200.0);
    }
    assert!(phone.replica.pending_listens().unwrap().unwrap().more);
    let mut uploads = 0;
    while phone.send(&host, true) {
        uploads += 1;
    }
    assert_eq!(uploads, 3);
    phone.sync(&host);
    assert_same(&host, &phone);
}

#[test]
fn nonsense_and_a_phone_without_a_library_record_nothing() {
    let host = Host::new();
    let mut phone = Phone::new("iPhone", &host);
    let bad = listen(TRACKS[0], NOW, f64::NAN);
    assert!(!phone.replica.record_listen(&bad, "skipped").unwrap());

    let dir = tempfile::tempdir().unwrap();
    let mut unpaired = open(&dir, "1.db");
    let heard = listen(TRACKS[0], NOW, 200.0);
    assert!(!unpaired.record_listen(&heard, "natural_end").unwrap());
}

#[test]
fn a_host_restored_from_a_backup_and_played_on_is_read_again() {
    let mut host = Host::new();
    host.play(TRACKS[0], NOW, 200.0);
    host.play(TRACKS[0], NOW, 200.0);
    let mut phone = Phone::new("iPhone", &host);
    phone.sync(&host);
    assert_same(&host, &phone);

    // Back to before the second play, then past where the phone was.
    host.conn
        .execute_batch(
            "DELETE FROM listen_events WHERE seq = 2; UPDATE library_meta SET listen_seq = 1;",
        )
        .unwrap();
    for _ in 0..3 {
        host.play(TRACKS[1], NOW, 200.0);
    }
    refresh_counters(&host.conn, TRACKS[0]).unwrap();
    phone.sync(&host);
    assert_same(&host, &phone);
}

#[test]
fn a_damaged_file_of_unsent_plays_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let unsent = dir.path().join("unsent.db");
    // Not a database at all, and one that is broken past its header.
    std::fs::write(&unsent, [7u8; 8192]).unwrap();
    drop(open(&dir, "one.db"));
    assert_eq!(
        std::fs::read(dir.path().join("unsent.db.damaged")).unwrap(),
        [7u8; 8192]
    );
    let mut bytes = std::fs::read(&unsent).unwrap();
    bytes[4096..].fill(0xff);
    std::fs::write(&unsent, &bytes).unwrap();
    drop(open(&dir, "one.db"));
    assert_eq!(
        std::fs::read(dir.path().join("unsent.db.damaged")).unwrap(),
        bytes
    );
    // And a sound one is left alone.
    let sound = std::fs::read(&unsent).unwrap();
    drop(open(&dir, "two.db"));
    assert_eq!(std::fs::read(&unsent).unwrap(), sound);
}
