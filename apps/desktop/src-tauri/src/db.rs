use crate::audio_properties::AudioProperties;
use crate::db_migrations;
use crate::ids::{EventId, PlaylistId, TrackId};
use crate::models::{
    ClearListenHistoryResult, ListenEventInput, LyricsFormat, LyricsLine, LyricsSource, Playlist,
    PlaylistImageMode, RecordListenEventResult, Track, TrackInput, TrackLyricsRecord,
    TrackMetadataUpdate,
};
use crate::position_key;
use crate::sources::{self, SourceRoots};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashMap;
use std::path::Path;

const TRACK_SELECT: &str = "SELECT tracks.id, tracks.title, tracks.artist, tracks.album, tracks.album_artist, tracks.track_number, tracks.total_tracks, tracks.disc_number, tracks.total_discs,
                tracks.year, tracks.genre, tracks.duration_seconds, tracks.sample_rate, tracks.bitrate, tracks.codec, tracks.rel_path,
                tracks.date_added, tracks.play_count, tracks.last_played_at, tracks.rating,
                tracks.recording_mbid, tracks.release_mbid, tracks.artist_mbids, tracks.album_artist_mbids, track_lyrics.format,
                tracks.source_id, tracks.missing_since, tracks.file_size";

const TRACK_FROM_JOIN: &str =
    "FROM tracks LEFT JOIN track_lyrics ON track_lyrics.track_id = tracks.id";

/// Map a [`TRACK_SELECT`] row, resolving its stored path to an absolute one.
fn map_track_row(row: &Row<'_>, roots: &SourceRoots) -> rusqlite::Result<Track> {
    let source_id: i64 = row.get(25)?;
    let rel_path: String = row.get(15)?;
    Ok(Track {
        id: row.get(0)?,
        title: row.get(1)?,
        artist: row.get(2)?,
        album: row.get(3)?,
        album_artist: row.get(4)?,
        track_number: row.get(5)?,
        total_tracks: row.get(6)?,
        disc_number: row.get(7)?,
        total_discs: row.get(8)?,
        year: row.get(9)?,
        genre: row.get(10)?,
        duration_seconds: row.get(11)?,
        sample_rate: row.get(12)?,
        bitrate: row.get(13)?,
        codec: row.get(14)?,
        file_path: roots.resolve(source_id, &rel_path),
        // Resolved from the artwork registry by `artwork_paths::hydrate_track_art_path`.
        art_path: None,
        date_added: row.get(16)?,
        play_count: row.get(17)?,
        last_played_at: row.get(18)?,
        rating: row.get(19)?,
        recording_mbid: crate::mbid::normalize_mbid(row.get::<_, Option<String>>(20)?.as_deref()),
        release_mbid: crate::mbid::normalize_mbid(row.get::<_, Option<String>>(21)?.as_deref()),
        artist_mbids: crate::mbid::parse_mbid_list(row.get::<_, Option<String>>(22)?.as_deref()),
        album_artist_mbids: crate::mbid::parse_mbid_list(
            row.get::<_, Option<String>>(23)?.as_deref(),
        ),
        lyrics_format: row
            .get::<_, Option<String>>(24)?
            .map(|value| parse_lyrics_format(&value)),
        source_id,
        missing_since: row.get(26)?,
        // -1 marks a size not read yet.
        file_size: row
            .get::<_, Option<i64>>(27)?
            .and_then(|size| u64::try_from(size).ok()),
    })
}

fn parse_playlist_image_mode(value: &str) -> PlaylistImageMode {
    match value {
        "custom" => PlaylistImageMode::Custom,
        "design" => PlaylistImageMode::Design,
        _ => PlaylistImageMode::Generated,
    }
}

fn playlist_image_mode_str(mode: PlaylistImageMode) -> &'static str {
    match mode {
        PlaylistImageMode::Generated => "generated",
        PlaylistImageMode::Design => "design",
        PlaylistImageMode::Custom => "custom",
    }
}

/// Cached MusicBrainz entity document (release / recording / artist).
pub fn get_musicbrainz_entity_json(
    conn: &Connection,
    kind: &str,
    mbid: &str,
) -> Result<Option<String>, rusqlite::Error> {
    conn.query_row(
        "SELECT json FROM musicbrainz_entities WHERE kind = ?1 AND mbid = ?2",
        params![kind, mbid],
        |row| row.get(0),
    )
    .optional()
}

/// Overwrite (or insert) a MusicBrainz entity document.
pub fn upsert_musicbrainz_entity(
    conn: &Connection,
    kind: &str,
    mbid: &str,
    json: &str,
    fetched_at: &str,
) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT INTO musicbrainz_entities (kind, mbid, json, fetched_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(kind, mbid) DO UPDATE SET
            json = excluded.json,
            fetched_at = excluded.fetched_at",
        params![kind, mbid, json, fetched_at],
    )?;
    Ok(())
}

/// Insert a MusicBrainz entity only when no row exists for `(kind, mbid)`.
/// Returns `true` when a row was inserted.
pub fn insert_musicbrainz_entity_if_absent(
    conn: &Connection,
    kind: &str,
    mbid: &str,
    json: &str,
    fetched_at: &str,
) -> Result<bool, rusqlite::Error> {
    let changed = conn.execute(
        "INSERT INTO musicbrainz_entities (kind, mbid, json, fetched_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(kind, mbid) DO NOTHING",
        params![kind, mbid, json, fetched_at],
    )?;
    Ok(changed > 0)
}

pub fn open(db_path: &Path) -> Result<Connection, rusqlite::Error> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let conn = Connection::open(db_path)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    let file_path = (db_path.as_os_str() != ":memory:").then_some(db_path);
    // The database sits in the Spiral folder, which locates the roots of
    // sources inside it. Record it before migrating: migration 3 needs it.
    let library_root = file_path.and_then(Path::parent);
    if let Some(library_root) = library_root {
        sources::attach_spiral_folder(&conn, library_root)?;
    }
    db_migrations::run(&conn, file_path)?;
    Ok(conn)
}

/// Open the library database as the app's live library: [`open`], then give
/// it a music folder if it has none (see [`sources::ensure_a_source`]).
pub fn open_library(db_path: &Path) -> Result<Connection, String> {
    let conn = open(db_path).map_err(|e| e.to_string())?;
    if let Some(library_root) = db_path.parent() {
        sources::ensure_a_source(&conn, library_root)?;
    }
    Ok(conn)
}

fn path_error(message: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(message.into())
}

/// The id of the track whose file is at `file_path`, in whichever source it
/// is stored.
pub fn track_id_for_path(
    conn: &Connection,
    file_path: &str,
) -> Result<Option<TrackId>, rusqlite::Error> {
    track_id_for_path_with(conn, &SourceRoots::load(conn)?, file_path)
}

fn track_id_for_path_with(
    conn: &Connection,
    roots: &SourceRoots,
    file_path: &str,
) -> Result<Option<TrackId>, rusqlite::Error> {
    let mut stmt = conn.prepare("SELECT id FROM tracks WHERE source_id = ?1 AND rel_path = ?2")?;
    for (source_id, rel_path) in roots.candidates(Path::new(file_path)) {
        if let Some(id) = stmt
            .query_row(params![source_id, rel_path], |row| row.get(0))
            .optional()?
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Insert a track, or refresh the row already at `input.file_path` (an
/// absolute path). `source_id` applies to new rows, whose file must be inside
/// that source's folder; an existing row keeps its source.
pub fn save_track(
    conn: &Connection,
    input: &TrackInput,
    source_id: i64,
) -> Result<TrackId, rusqlite::Error> {
    let date_added = Utc::now().to_rfc3339();
    let rating = input.rating.unwrap_or(0);
    let (recording_mbid, release_mbid, artist_mbids, album_artist_mbids) = crate::mbid::sql_values(
        input.recording_mbid.as_deref(),
        input.release_mbid.as_deref(),
        &input.artist_mbids,
        &input.album_artist_mbids,
    );
    let roots = SourceRoots::load(conn)?;
    let (source_id, rel_path) = match track_id_for_path_with(conn, &roots, &input.file_path)? {
        Some(id) => conn.query_row(
            "SELECT source_id, rel_path FROM tracks WHERE id = ?1",
            params![id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?,
        None => (
            source_id,
            roots
                .relative_path(source_id, Path::new(&input.file_path))
                .map_err(path_error)?,
        ),
    };
    conn.execute(
        "INSERT INTO tracks (
            id, title, artist, album, album_artist, track_number, total_tracks, disc_number, total_discs,
            year, genre, duration_seconds, sample_rate, bitrate, codec,
            rel_path, date_added, rating,
            recording_mbid, release_mbid, artist_mbids, album_artist_mbids, source_id
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)
        ON CONFLICT(source_id, rel_path) DO UPDATE SET
            title = excluded.title,
            artist = excluded.artist,
            album = excluded.album,
            album_artist = excluded.album_artist,
            track_number = excluded.track_number,
            total_tracks = excluded.total_tracks,
            disc_number = excluded.disc_number,
            total_discs = excluded.total_discs,
            year = excluded.year,
            genre = excluded.genre,
            duration_seconds = excluded.duration_seconds,
            sample_rate = excluded.sample_rate,
            bitrate = excluded.bitrate,
            codec = excluded.codec,
            recording_mbid = excluded.recording_mbid,
            release_mbid = excluded.release_mbid,
            artist_mbids = excluded.artist_mbids,
            album_artist_mbids = excluded.album_artist_mbids,
            rating = CASE
                WHEN tracks.rating = 0 AND excluded.rating != 0
                THEN excluded.rating
                ELSE tracks.rating
            END",
        params![
            TrackId::new(),
            input.title,
            input.artist,
            input.album,
            input.album_artist,
            input.track_number,
            input.total_tracks,
            input.disc_number,
            input.total_discs,
            input.year,
            input.genre,
            input.duration_seconds,
            input.sample_rate,
            input.bitrate,
            input.codec,
            rel_path,
            date_added,
            rating,
            recording_mbid,
            release_mbid,
            artist_mbids,
            album_artist_mbids,
            source_id,
        ],
    )?;

    let id = conn.query_row(
        "SELECT id FROM tracks WHERE source_id = ?1 AND rel_path = ?2",
        params![source_id, rel_path],
        |row| row.get(0),
    )?;
    Ok(id)
}

/// Insert a listen event. Qualifying events bump `play_count` and `last_played_at`.
///
/// A close counts as a play when any of:
/// - `completion == "natural_end"`, or
/// - `listened_seconds >= 30`, or
/// - `listened_seconds >= 50%` of known `track_duration_seconds`
///
/// Short skips are still stored; they do not inflate counters.
pub const LISTEN_QUALIFY_SECONDS: f64 = 30.0;
pub const LISTEN_QUALIFY_RATIO: f64 = 0.5;

pub fn listen_event_qualifies(event: &ListenEventInput) -> bool {
    listen_qualifies(
        &event.completion,
        event.listened_seconds,
        event.track_duration_seconds,
    )
}

/// The qualifying rule on its own fields, so stored events can be judged by the same rule that
/// decided whether they bumped `play_count`.
pub fn listen_qualifies(
    completion: &str,
    listened_seconds: f64,
    track_duration_seconds: Option<f64>,
) -> bool {
    if completion == "natural_end" {
        return true;
    }
    if listened_seconds >= LISTEN_QUALIFY_SECONDS {
        return true;
    }
    if let Some(duration) = track_duration_seconds {
        if duration > 0.0 && listened_seconds >= duration * LISTEN_QUALIFY_RATIO {
            return true;
        }
    }
    false
}

fn track_listen_counters(
    conn: &Connection,
    track_id: &TrackId,
) -> Result<(u32, String), rusqlite::Error> {
    conn.query_row(
        "SELECT play_count, COALESCE(last_played_at, '') FROM tracks WHERE id = ?1",
        params![track_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

/// Return current counters without inserting (recording disabled).
pub fn skip_listen_event_recording(
    conn: &Connection,
    track_id: &TrackId,
) -> Result<RecordListenEventResult, rusqlite::Error> {
    let (play_count, last_played_at) = track_listen_counters(conn, track_id)?;
    Ok(RecordListenEventResult {
        event_id: EventId::default(),
        play_count,
        last_played_at,
        counted: false,
        recorded: false,
    })
}

pub fn record_listen_event(
    conn: &mut Connection,
    event: &ListenEventInput,
) -> Result<RecordListenEventResult, rusqlite::Error> {
    let qualifies = listen_event_qualifies(event);
    let tx = conn.transaction()?;
    let event_id = EventId::new();

    tx.execute(
        "INSERT INTO listen_events (
            id, track_id, started_at, ended_at, listened_seconds,
            library_listened_seconds, skin_listened_seconds,
            track_duration_seconds, completion, source, ui_mode,
            theme_id, theme_name, skin_id, skin_name, visualizer_id, visualizer_name
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            event_id,
            event.track_id,
            event.started_at,
            event.ended_at,
            event.listened_seconds,
            event.library_listened_seconds,
            event.skin_listened_seconds,
            event.track_duration_seconds,
            event.completion,
            event.source,
            event.ui_mode,
            event.theme_id,
            event.theme_name,
            event.skin_id,
            event.skin_name,
            event.visualizer_id,
            event.visualizer_name,
        ],
    )?;
    if qualifies {
        tx.execute(
            "UPDATE tracks SET
                play_count = play_count + 1,
                last_played_at = ?1
             WHERE id = ?2",
            params![event.ended_at, event.track_id],
        )?;
    }

    let (play_count, last_played_at) = track_listen_counters(&tx, &event.track_id)?;

    tx.commit()?;

    Ok(RecordListenEventResult {
        event_id,
        play_count,
        last_played_at: if qualifies {
            event.ended_at.clone()
        } else {
            last_played_at
        },
        counted: qualifies,
        recorded: true,
    })
}

/// Clear listen history.
///
/// When `within_hours` is `Some(h)`, deletes events with `ended_at` in the last
/// `h` hours (browser-style “clear recent”). When `None`, deletes all events and
/// resets `play_count` / `last_played_at` on every track.
pub fn clear_listen_events(
    conn: &Connection,
    within_hours: Option<u32>,
) -> Result<ClearListenHistoryResult, rusqlite::Error> {
    let deleted = if let Some(hours) = within_hours {
        let cutoff = (Utc::now() - chrono::Duration::hours(i64::from(hours)))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let n = conn.execute(
            "DELETE FROM listen_events WHERE ended_at >= ?1",
            params![cutoff],
        )?;
        n as u64
    } else {
        let n = conn.execute("DELETE FROM listen_events", [])?;
        n as u64
    };

    let reset_counters = within_hours.is_none();
    if reset_counters {
        conn.execute(
            "UPDATE tracks SET play_count = 0, last_played_at = NULL",
            [],
        )?;
    }

    Ok(ClearListenHistoryResult {
        deleted_events: deleted,
        reset_counters,
    })
}

pub fn set_track_rating(
    conn: &Connection,
    id: &TrackId,
    rating: u8,
) -> Result<u8, rusqlite::Error> {
    conn.execute(
        "UPDATE tracks SET rating = ?1 WHERE id = ?2",
        params![rating, id],
    )?;
    conn.query_row(
        "SELECT rating FROM tracks WHERE id = ?1",
        params![id],
        |row| row.get(0),
    )
}

pub fn get_all_tracks(conn: &Connection) -> Result<Vec<Track>, rusqlite::Error> {
    let sql = format!(
        "{TRACK_SELECT}
         {TRACK_FROM_JOIN}
         ORDER BY artist COLLATE NOCASE, album COLLATE NOCASE, track_number"
    );
    let roots = SourceRoots::load(conn)?;
    let mut stmt = conn.prepare(&sql)?;

    let tracks = stmt
        .query_map([], |row| map_track_row(row, &roots))?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(tracks)
}

pub fn update_track(
    conn: &Connection,
    id: &TrackId,
    metadata: &TrackMetadataUpdate,
    file_path: Option<&str>,
    audio_properties: Option<&AudioProperties>,
) -> Result<(), rusqlite::Error> {
    let (recording_mbid, release_mbid, artist_mbids, album_artist_mbids) = crate::mbid::sql_values(
        metadata.recording_mbid.as_deref(),
        metadata.release_mbid.as_deref(),
        &metadata.artist_mbids,
        &metadata.album_artist_mbids,
    );
    // A new file may sit in another source's folder (a replacement picked
    // from elsewhere); the track follows it.
    let location = match file_path {
        Some(path) => {
            let source_id: i64 = conn.query_row(
                "SELECT source_id FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )?;
            let location = SourceRoots::load(conn)?
                .locate(Path::new(path), source_id)
                .ok_or_else(|| {
                    path_error(format!(
                        "{}: {path} is not inside a source folder",
                        sources::NO_SOURCE
                    ))
                })?;
            Some(location)
        }
        None => None,
    };
    if let Some((source_id, rel_path)) = &location {
        conn.execute(
            "UPDATE tracks SET source_id = ?1, rel_path = ?2 WHERE id = ?3",
            params![source_id, rel_path, id],
        )?;
    }
    if let Some(path) = location.as_ref().map(|(_, rel)| rel.as_str()) {
        if let Some(audio) = audio_properties {
            conn.execute(
                "UPDATE tracks SET
                    title = ?1,
                    artist = ?2,
                    album = ?3,
                    album_artist = ?4,
                    track_number = ?5,
                    total_tracks = ?6,
                    disc_number = ?7,
                    total_discs = ?8,
                    year = ?9,
                    genre = ?10,
                    recording_mbid = ?11,
                    release_mbid = ?12,
                    artist_mbids = ?13,
                    album_artist_mbids = ?14,
                    rel_path = ?15,
                    sample_rate = ?16,
                    bitrate = ?17,
                    codec = ?18
                 WHERE id = ?19",
                params![
                    metadata.title,
                    metadata.artist,
                    metadata.album,
                    metadata.album_artist,
                    metadata.track_number,
                    metadata.total_tracks,
                    metadata.disc_number,
                    metadata.total_discs,
                    metadata.year,
                    metadata.genre,
                    recording_mbid,
                    release_mbid,
                    artist_mbids,
                    album_artist_mbids,
                    path,
                    audio.sample_rate,
                    audio.bitrate,
                    audio.codec,
                    id,
                ],
            )?;
        } else {
            conn.execute(
                "UPDATE tracks SET
                    title = ?1,
                    artist = ?2,
                    album = ?3,
                    album_artist = ?4,
                    track_number = ?5,
                    total_tracks = ?6,
                    disc_number = ?7,
                    total_discs = ?8,
                    year = ?9,
                    genre = ?10,
                    recording_mbid = ?11,
                    release_mbid = ?12,
                    artist_mbids = ?13,
                    album_artist_mbids = ?14,
                    rel_path = ?15
                 WHERE id = ?16",
                params![
                    metadata.title,
                    metadata.artist,
                    metadata.album,
                    metadata.album_artist,
                    metadata.track_number,
                    metadata.total_tracks,
                    metadata.disc_number,
                    metadata.total_discs,
                    metadata.year,
                    metadata.genre,
                    recording_mbid,
                    release_mbid,
                    artist_mbids,
                    album_artist_mbids,
                    path,
                    id,
                ],
            )?;
        }
    } else {
        conn.execute(
            "UPDATE tracks SET
                title = ?1,
                artist = ?2,
                album = ?3,
                album_artist = ?4,
                track_number = ?5,
                total_tracks = ?6,
                disc_number = ?7,
                total_discs = ?8,
                year = ?9,
                genre = ?10,
                recording_mbid = ?11,
                release_mbid = ?12,
                artist_mbids = ?13,
                album_artist_mbids = ?14
             WHERE id = ?15",
            params![
                metadata.title,
                metadata.artist,
                metadata.album,
                metadata.album_artist,
                metadata.track_number,
                metadata.total_tracks,
                metadata.disc_number,
                metadata.total_discs,
                metadata.year,
                metadata.genre,
                recording_mbid,
                release_mbid,
                artist_mbids,
                album_artist_mbids,
                id,
            ],
        )?;
    }
    Ok(())
}

/// Move a track to another source, e.g. after its file moved into the tracks
/// folder. Its file must be inside the new source's folder.
pub fn set_track_source(
    conn: &Connection,
    id: &TrackId,
    source_id: i64,
) -> Result<(), rusqlite::Error> {
    let roots = SourceRoots::load(conn)?;
    let (old_source, old_rel): (i64, String) = conn.query_row(
        "SELECT source_id, rel_path FROM tracks WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let file_path = roots.resolve(old_source, &old_rel);
    let rel_path = roots
        .relative_path(source_id, Path::new(&file_path))
        .map_err(path_error)?;
    conn.execute(
        "UPDATE tracks SET source_id = ?1, rel_path = ?2 WHERE id = ?3",
        params![source_id, rel_path, id],
    )?;
    Ok(())
}

pub fn get_tracks_for_source(
    conn: &Connection,
    source_id: i64,
) -> Result<Vec<Track>, rusqlite::Error> {
    let sql = format!("{TRACK_SELECT} {TRACK_FROM_JOIN} WHERE tracks.source_id = ?1");
    let roots = SourceRoots::load(conn)?;
    let mut stmt = conn.prepare(&sql)?;
    let tracks = stmt
        .query_map(params![source_id], |row| map_track_row(row, &roots))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(tracks)
}

pub fn get_track_by_id(conn: &Connection, id: &TrackId) -> Result<Option<Track>, rusqlite::Error> {
    let sql = format!("{TRACK_SELECT} {TRACK_FROM_JOIN} WHERE tracks.id = ?1");
    let roots = SourceRoots::load(conn)?;
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(map_track_row(row, &roots)?))
    } else {
        Ok(None)
    }
}

pub fn delete_track(conn: &Connection, id: &TrackId) -> Result<bool, rusqlite::Error> {
    let deleted = conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
    Ok(deleted > 0)
}

/// Remove a track and remember its file as removed from the library, so a
/// rescan of its source doesn't add it back. Use when the file may stay on
/// disk. Returns the file's path relative to its source, or `None` when
/// there was no such track.
pub fn delete_track_keep_excluded(
    conn: &Connection,
    id: &TrackId,
) -> Result<Option<String>, rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    let row: Option<(i64, String)> = tx
        .query_row(
            "SELECT source_id, rel_path FROM tracks WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((source_id, rel_path)) = row else {
        return Ok(None);
    };
    tx.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
    tx.execute(
        "INSERT OR REPLACE INTO removed_tracks (source_id, rel_path, path_key, removed_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            source_id,
            rel_path,
            crate::track_identity::path_key(&rel_path),
            Utc::now().to_rfc3339()
        ],
    )?;
    tx.commit()?;
    Ok(Some(rel_path))
}

/// The files of `source_id` the user removed from the library, oldest removal
/// first, as `(path relative to the source, path_key of it)`.
pub fn removed_tracks(
    conn: &Connection,
    source_id: i64,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT rel_path, path_key FROM removed_tracks
         WHERE source_id = ?1 ORDER BY removed_at, rel_path",
    )?;
    let rows = stmt
        .query_map(params![source_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Forget that `rel_path` was removed from `source_id`, so it can be added
/// again. Returns whether it was remembered.
pub fn clear_removed_track(
    conn: &Connection,
    source_id: i64,
    rel_path: &str,
) -> Result<bool, rusqlite::Error> {
    let cleared = conn.execute(
        "DELETE FROM removed_tracks WHERE source_id = ?1 AND path_key = ?2",
        params![source_id, crate::track_identity::path_key(rel_path)],
    )?;
    Ok(cleared > 0)
}

/// A playlist's tracks in order, each with its position key.
fn playlist_track_keys(
    conn: &Connection,
    playlist_id: &PlaylistId,
) -> Result<Vec<(TrackId, String)>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT track_id, position FROM playlist_tracks
         WHERE playlist_id = ?1
         ORDER BY position ASC, track_id ASC",
    )?;
    let rows = stmt
        .query_map(params![playlist_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn playlist_track_ids(
    conn: &Connection,
    playlist_id: &PlaylistId,
) -> Result<Vec<TrackId>, rusqlite::Error> {
    Ok(playlist_track_keys(conn, playlist_id)?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

fn position_error(err: position_key::PositionKeyError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(err))
}

/// Check that `desired` holds exactly the ids of `current`, each once.
fn check_same_ids<T: Eq + std::hash::Hash>(
    current: &[(T, String)],
    desired: &[T],
    what: &str,
) -> Result<(), rusqlite::Error> {
    let current_set: std::collections::HashSet<&T> = current.iter().map(|(id, _)| id).collect();
    let desired_set: std::collections::HashSet<&T> = desired.iter().collect();
    if current.len() != desired.len() || desired_set.len() != desired.len() {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "{what} length mismatch"
        )));
    }
    if desired_set != current_set {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "{what} contain unknown items"
        )));
    }
    Ok(())
}

pub fn get_all_playlists(conn: &Connection) -> Result<Vec<Playlist>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, title, description, date_created, last_used_at, image_mode,
                cover_background, cover_background_end, cover_icon
         FROM playlists
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, PlaylistId>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
        ))
    })?;

    let mut playlists = Vec::new();
    for row in rows {
        let (
            id,
            title,
            description,
            date_created,
            last_used_at,
            image_mode,
            cover_background,
            cover_background_end,
            cover_icon,
        ) = row?;
        let track_ids = playlist_track_ids(conn, &id)?;
        playlists.push(Playlist {
            id,
            title,
            description,
            date_created,
            last_used_at,
            track_ids,
            image_mode: parse_playlist_image_mode(&image_mode),
            // Resolved from the artwork registry by the playlist commands.
            custom_image_path: None,
            cover_background,
            cover_background_end,
            cover_icon,
        });
    }
    Ok(playlists)
}

/// A playlist's title and cover fields, without its tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistCover {
    pub id: PlaylistId,
    pub title: String,
    pub image_mode: PlaylistImageMode,
    pub cover_background: Option<String>,
    pub cover_background_end: Option<String>,
    pub cover_icon: Option<String>,
}

const PLAYLIST_COVER_COLUMNS: &str =
    "id, title, image_mode, cover_background, cover_background_end, cover_icon";

fn map_playlist_cover(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlaylistCover> {
    Ok(PlaylistCover {
        id: row.get(0)?,
        title: row.get(1)?,
        image_mode: parse_playlist_image_mode(&row.get::<_, String>(2)?),
        cover_background: row.get(3)?,
        cover_background_end: row.get(4)?,
        cover_icon: row.get(5)?,
    })
}

/// One playlist's cover fields.
pub fn get_playlist_cover(
    conn: &Connection,
    id: &PlaylistId,
) -> Result<Option<PlaylistCover>, rusqlite::Error> {
    conn.query_row(
        &format!("SELECT {PLAYLIST_COVER_COLUMNS} FROM playlists WHERE id = ?1"),
        params![id],
        map_playlist_cover,
    )
    .optional()
}

/// Every design-mode playlist's cover fields, in sidebar order.
pub fn design_playlist_covers(conn: &Connection) -> Result<Vec<PlaylistCover>, rusqlite::Error> {
    conn.prepare(&format!(
        "SELECT {PLAYLIST_COVER_COLUMNS} FROM playlists WHERE image_mode = ?1
         ORDER BY position ASC, id ASC"
    ))?
    .query_map(
        params![playlist_image_mode_str(PlaylistImageMode::Design)],
        map_playlist_cover,
    )?
    .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn create_playlist(
    conn: &Connection,
    title: &str,
    description: Option<&str>,
    image_mode: PlaylistImageMode,
    cover_background: Option<&str>,
    cover_background_end: Option<&str>,
    cover_icon: Option<&str>,
) -> Result<PlaylistId, rusqlite::Error> {
    let now = Utc::now().to_rfc3339();
    let last: Option<String> =
        conn.query_row("SELECT MAX(position) FROM playlists", [], |row| row.get(0))?;
    let position = position_key::key_between(last.as_deref(), None).map_err(position_error)?;
    let id = PlaylistId::new();
    conn.execute(
        "INSERT INTO playlists (
            id, title, description, date_created, last_used_at, image_mode,
            cover_background, cover_background_end, cover_icon, position
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            title,
            description,
            now,
            now,
            playlist_image_mode_str(image_mode),
            cover_background,
            cover_background_end,
            cover_icon,
            position,
        ],
    )?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
pub fn update_playlist(
    conn: &Connection,
    id: &PlaylistId,
    title: &str,
    description: Option<&str>,
    image_mode: PlaylistImageMode,
    cover_background: Option<&str>,
    cover_background_end: Option<&str>,
    cover_icon: Option<&str>,
) -> Result<(), rusqlite::Error> {
    conn.execute(
        "UPDATE playlists SET title = ?1, description = ?2, image_mode = ?3,
         cover_background = ?4, cover_background_end = ?5, cover_icon = ?6
         WHERE id = ?7",
        params![
            title,
            description,
            playlist_image_mode_str(image_mode),
            cover_background,
            cover_background_end,
            cover_icon,
            id,
        ],
    )?;
    Ok(())
}

pub fn touch_playlist(conn: &Connection, id: &PlaylistId) -> Result<(), rusqlite::Error> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE playlists SET last_used_at = ?1 WHERE id = ?2",
        params![now, id],
    )?;
    Ok(())
}

pub fn delete_playlist(conn: &Connection, id: &PlaylistId) -> Result<bool, rusqlite::Error> {
    let deleted = conn.execute("DELETE FROM playlists WHERE id = ?1", params![id])?;
    Ok(deleted > 0)
}

/// Append tracks to the end of a playlist, skipping any it already holds: a track is in a playlist
/// at most once.
pub fn add_tracks_to_playlist(
    conn: &Connection,
    playlist_id: &PlaylistId,
    track_ids: &[TrackId],
) -> Result<(), rusqlite::Error> {
    if track_ids.is_empty() {
        return Ok(());
    }

    let current = playlist_track_keys(conn, playlist_id)?;
    let mut seen: std::collections::HashSet<&TrackId> = current.iter().map(|(id, _)| id).collect();
    let new_ids: Vec<&TrackId> = track_ids.iter().filter(|id| seen.insert(*id)).collect();
    let last = current.iter().map(|(_, key)| key.as_str()).max();
    let keys = position_key::keys_between(last, None, new_ids.len()).map_err(position_error)?;

    for (track_id, position) in new_ids.into_iter().zip(keys) {
        conn.execute(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES (?1, ?2, ?3)",
            params![playlist_id, track_id, position],
        )?;
    }

    touch_playlist(conn, playlist_id)?;
    Ok(())
}

pub fn remove_tracks_from_playlist(
    conn: &Connection,
    playlist_id: &PlaylistId,
    track_ids: &[TrackId],
) -> Result<(), rusqlite::Error> {
    if track_ids.is_empty() {
        return Ok(());
    }

    for track_id in track_ids {
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )?;
    }

    touch_playlist(conn, playlist_id)?;
    Ok(())
}

/// Put a playlist's tracks in `track_ids` order. Only tracks that moved get a new position key,
/// so a reorder made on another device merges track by track.
pub fn reorder_playlist_tracks(
    conn: &Connection,
    playlist_id: &PlaylistId,
    track_ids: &[TrackId],
) -> Result<(), rusqlite::Error> {
    let current = playlist_track_keys(conn, playlist_id)?;
    check_same_ids(&current, track_ids, "track_ids")?;

    for (track_id, position) in
        position_key::reorder(&current, track_ids).map_err(position_error)?
    {
        conn.execute(
            "UPDATE playlist_tracks SET position = ?1
             WHERE playlist_id = ?2 AND track_id = ?3",
            params![position, playlist_id, track_id],
        )?;
    }

    touch_playlist(conn, playlist_id)?;
    Ok(())
}

/// Every playlist in sidebar order, each with its position key.
fn playlist_keys(conn: &Connection) -> Result<Vec<(PlaylistId, String)>, rusqlite::Error> {
    let mut stmt =
        conn.prepare("SELECT id, position FROM playlists ORDER BY position ASC, id ASC")?;
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Put the sidebar's playlists in `playlist_ids` order, rewriting only the ones that moved.
pub fn reorder_playlists(
    conn: &Connection,
    playlist_ids: &[PlaylistId],
) -> Result<(), rusqlite::Error> {
    let current = playlist_keys(conn)?;
    check_same_ids(&current, playlist_ids, "playlist_ids")?;

    for (playlist_id, position) in
        position_key::reorder(&current, playlist_ids).map_err(position_error)?
    {
        conn.execute(
            "UPDATE playlists SET position = ?1 WHERE id = ?2",
            params![position, playlist_id],
        )?;
    }

    Ok(())
}

/// Whether a track row points at `file_path`.
pub fn has_track_file_path(conn: &Connection, file_path: &str) -> Result<bool, rusqlite::Error> {
    Ok(track_id_for_path(conn, file_path)?.is_some())
}

/// Every track's absolute file path.
pub fn list_file_paths(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
    let roots = SourceRoots::load(conn)?;
    let mut stmt = conn.prepare("SELECT source_id, rel_path FROM tracks")?;
    let paths = stmt
        .query_map([], |row| {
            Ok(roots.resolve(row.get(0)?, &row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(paths)
}

fn lyrics_format_to_str(format: LyricsFormat) -> &'static str {
    match format {
        LyricsFormat::Plain => "plain",
        LyricsFormat::LineSynced => "line_synced",
        LyricsFormat::WordSynced => "word_synced",
        LyricsFormat::Instrumental => "instrumental",
    }
}

fn parse_lyrics_format(value: &str) -> LyricsFormat {
    match value {
        "line_synced" => LyricsFormat::LineSynced,
        "word_synced" => LyricsFormat::WordSynced,
        "instrumental" => LyricsFormat::Instrumental,
        _ => LyricsFormat::Plain,
    }
}

fn lyrics_source_to_str(source: &LyricsSource) -> &'static str {
    match source {
        LyricsSource::Manual => "manual",
        LyricsSource::Embedded => "embedded",
        LyricsSource::Sidecar => "sidecar",
        LyricsSource::Lrclib => "lrclib",
    }
}

fn parse_lyrics_source(value: &str) -> Option<LyricsSource> {
    match value {
        "manual" => Some(LyricsSource::Manual),
        "embedded" => Some(LyricsSource::Embedded),
        "sidecar" => Some(LyricsSource::Sidecar),
        "lrclib" => Some(LyricsSource::Lrclib),
        _ => None,
    }
}

fn map_track_lyrics_row(row: &Row<'_>) -> rusqlite::Result<TrackLyricsRecord> {
    let track_id: TrackId = row.get(0)?;
    let format = parse_lyrics_format(&row.get::<_, String>(1)?);
    let source = row
        .get::<_, Option<String>>(2)?
        .and_then(|value| parse_lyrics_source(&value));
    let lines_json: String = row.get(3)?;
    let lines: Vec<LyricsLine> = serde_json::from_str(&lines_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(TrackLyricsRecord {
        track_id,
        format,
        source,
        lines,
        plain_text: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

pub fn get_track_lyrics(
    conn: &Connection,
    track_id: &TrackId,
) -> Result<Option<TrackLyricsRecord>, rusqlite::Error> {
    conn.query_row(
        "SELECT track_id, format, source, lines_json, plain_text, updated_at
         FROM track_lyrics WHERE track_id = ?1",
        params![track_id],
        map_track_lyrics_row,
    )
    .optional()
}

pub fn upsert_track_lyrics(
    conn: &Connection,
    record: &TrackLyricsRecord,
) -> Result<(), rusqlite::Error> {
    let lines_json = serde_json::to_string(&record.lines)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let source = record.source.as_ref().map(lyrics_source_to_str);
    conn.execute(
        "INSERT INTO track_lyrics (track_id, format, source, lines_json, plain_text, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(track_id) DO UPDATE SET
            format = excluded.format,
            source = excluded.source,
            lines_json = excluded.lines_json,
            plain_text = excluded.plain_text,
            updated_at = excluded.updated_at",
        params![
            record.track_id,
            lyrics_format_to_str(record.format.clone()),
            source,
            lines_json,
            record.plain_text,
            record.updated_at,
        ],
    )?;
    Ok(())
}

/// Note that an LRCLIB result was applied to a track. Re-applying keeps the
/// first-applied time.
pub fn record_lyrics_attempt(
    conn: &Connection,
    track_id: &TrackId,
    lrclib_id: i64,
) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT OR IGNORE INTO track_lyrics_attempts (track_id, lrclib_id, applied_at)
         VALUES (?1, ?2, ?3)",
        params![track_id, lrclib_id, chrono::Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// LRCLIB ids already applied to a track.
pub fn list_lyrics_attempts(
    conn: &Connection,
    track_id: &TrackId,
) -> Result<Vec<i64>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT lrclib_id FROM track_lyrics_attempts WHERE track_id = ?1 ORDER BY applied_at",
    )?;
    let rows = stmt.query_map(params![track_id], |r| r.get(0))?;
    rows.collect()
}

pub fn delete_track_lyrics(conn: &Connection, track_id: &TrackId) -> Result<(), rusqlite::Error> {
    conn.execute(
        "DELETE FROM track_lyrics WHERE track_id = ?1",
        params![track_id],
    )?;
    Ok(())
}

/// Batch load lyrics for multiple tracks (library hydration — Phase 2).
#[allow(dead_code)]
pub fn get_lyrics_for_track_ids(
    conn: &Connection,
    ids: &[TrackId],
) -> Result<HashMap<TrackId, TrackLyricsRecord>, rusqlite::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let placeholders = (0..ids.len()).map(|_| "?").collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT track_id, format, source, lines_json, plain_text, updated_at
         FROM track_lyrics WHERE track_id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), map_track_lyrics_row)?;
    let mut lyrics = HashMap::new();
    for row in rows {
        let record = row?;
        lyrics.insert(record.track_id.clone(), record);
    }
    Ok(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{LyricsFormat, LyricsLine, LyricsSource, TrackInput, TrackMetadataUpdate};
    use crate::source_test_support::native_path;
    use crate::sources::LibraryRoots;

    /// The source [`test_conn`] adds, rooted at `/music`.
    const MUSIC_SOURCE_ID: i64 = 1;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        db_migrations::run(&conn, None).unwrap();
        conn.execute(
            "INSERT INTO sources (name, root_path, created_at) VALUES ('Music', ?1, 'now')",
            [native_path("/music")],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), MUSIC_SOURCE_ID);
        conn
    }

    fn sample_input(path: &str) -> TrackInput {
        TrackInput {
            title: "Song".into(),
            artist: None,
            album: None,
            album_artist: None,
            track_number: None,
            total_tracks: None,
            disc_number: None,
            total_discs: None,
            year: None,
            genre: None,
            duration_seconds: None,
            sample_rate: None,
            bitrate: None,
            codec: None,
            file_path: native_path(path),
            art_path: None,
            rating: None,
            lyrics: None,
            ..Default::default()
        }
    }

    fn sample_listen(track_id: &TrackId, completion: &str) -> ListenEventInput {
        ListenEventInput {
            track_id: track_id.clone(),
            started_at: "2026-07-13T12:00:00Z".into(),
            ended_at: "2026-07-13T12:01:00Z".into(),
            listened_seconds: 60.0,
            library_listened_seconds: 60.0,
            skin_listened_seconds: 0.0,
            track_duration_seconds: Some(180.0),
            completion: completion.into(),
            source: "library".into(),
            ui_mode: "library".into(),
            theme_id: None,
            theme_name: None,
            skin_id: None,
            skin_name: None,
            visualizer_id: None,
            visualizer_name: None,
        }
    }

    fn listen_event_count(conn: &Connection, track_id: &TrackId) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM listen_events WHERE track_id = ?1",
            params![track_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn save_track_preserves_date_added_on_reimport() {
        let conn = test_conn();
        let path = "/music/song.mp3";

        let id = save_track(&conn, &sample_input(path), MUSIC_SOURCE_ID).unwrap();
        let first = get_track_by_id(&conn, &id).unwrap().unwrap();
        let first_added = first.date_added.clone();

        std::thread::sleep(std::time::Duration::from_millis(5));

        let mut updated = sample_input(path);
        updated.title = "Renamed".into();
        save_track(&conn, &updated, MUSIC_SOURCE_ID).unwrap();

        let second = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(second.title, "Renamed");
        assert_eq!(second.date_added, first_added);
    }

    #[test]
    fn reorder_playlist_tracks_updates_order() {
        let conn = test_conn();
        let [a, b, c] = ["a", "b", "c"].map(|name| {
            save_track(
                &conn,
                &sample_input(&format!("/music/{name}.mp3")),
                MUSIC_SOURCE_ID,
            )
            .unwrap()
        });

        let playlist_id = create_playlist(
            &conn,
            "Mix",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();
        add_tracks_to_playlist(&conn, &playlist_id, &[a.clone(), b.clone(), c.clone()]).unwrap();
        assert_eq!(
            playlist_track_ids(&conn, &playlist_id).unwrap(),
            vec![a.clone(), b.clone(), c.clone()]
        );
        let keys_before = playlist_track_keys(&conn, &playlist_id).unwrap();

        // Moving one track rewrites only its own position.
        reorder_playlist_tracks(&conn, &playlist_id, &[c.clone(), a.clone(), b.clone()]).unwrap();
        assert_eq!(
            playlist_track_ids(&conn, &playlist_id).unwrap(),
            vec![c.clone(), a.clone(), b.clone()]
        );
        let keys_after = playlist_track_keys(&conn, &playlist_id).unwrap();
        let changed: Vec<&TrackId> = keys_after
            .iter()
            .filter(|row| !keys_before.contains(row))
            .map(|(id, _)| id)
            .collect();
        assert_eq!(changed, vec![&c]);

        // A track is in a playlist at most once; adding it again changes nothing.
        add_tracks_to_playlist(&conn, &playlist_id, &[a.clone(), a.clone()]).unwrap();
        assert_eq!(
            playlist_track_ids(&conn, &playlist_id).unwrap(),
            vec![c, a, b]
        );
    }

    #[test]
    fn reorder_playlists_updates_sidebar_order() {
        let conn = test_conn();
        let zebra = create_playlist(
            &conn,
            "Zebra",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();
        let alpha = create_playlist(
            &conn,
            "Alpha",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();
        let middle = create_playlist(
            &conn,
            "Middle",
            None,
            PlaylistImageMode::Generated,
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(
            get_all_playlists(&conn)
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            vec![zebra.clone(), alpha.clone(), middle.clone()]
        );

        reorder_playlists(&conn, &[alpha.clone(), middle.clone(), zebra.clone()]).unwrap();
        assert_eq!(
            get_all_playlists(&conn)
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            vec![alpha.clone(), middle, zebra.clone()]
        );

        assert!(reorder_playlists(&conn, &[alpha.clone(), alpha.clone(), zebra.clone()]).is_err());
    }

    #[test]
    fn record_listen_event_inserts_and_updates_counters() {
        let mut conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();

        let mut event = sample_listen(&id, "natural_end");
        event.ended_at = "2026-07-13T12:03:00Z".into();
        event.listened_seconds = 180.0;
        event.library_listened_seconds = 40.0;
        event.skin_listened_seconds = 140.0;
        event.ui_mode = "skin".into();
        event.theme_id = Some("obsidian".into());
        event.theme_name = Some("Obsidian".into());
        event.skin_id = Some("vanilla".into());
        event.skin_name = Some("Spiral Default".into());
        event.visualizer_id = Some("bars".into());
        event.visualizer_name = Some("Bars".into());

        let result = record_listen_event(&mut conn, &event).unwrap();

        assert_eq!(
            uuid::Uuid::parse_str(result.event_id.as_str())
                .unwrap()
                .get_version_num(),
            7
        );
        assert_eq!(result.play_count, 1);
        assert!(result.counted);
        assert!(result.recorded);
        assert_eq!(result.last_played_at, "2026-07-13T12:03:00Z");

        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(track.play_count, 1);
        assert_eq!(
            track.last_played_at.as_deref(),
            Some("2026-07-13T12:03:00Z")
        );

        assert_eq!(listen_event_count(&conn, &id), 1);

        let (completion, theme_id, theme_name, skin_name, ui_mode, lib_s, skin_s): (
            String,
            String,
            String,
            String,
            String,
            f64,
            f64,
        ) = conn
            .query_row(
                "SELECT completion, theme_id, theme_name, skin_name, ui_mode,
                        library_listened_seconds, skin_listened_seconds
                 FROM listen_events WHERE id = ?1",
                params![result.event_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(completion, "natural_end");
        assert_eq!(theme_id, "obsidian");
        assert_eq!(theme_name, "Obsidian");
        assert_eq!(skin_name, "Spiral Default");
        assert_eq!(ui_mode, "skin");
        assert_eq!(lib_s, 40.0);
        assert_eq!(skin_s, 140.0);
    }

    #[test]
    fn record_listen_event_short_skip_does_not_count() {
        let mut conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();

        let mut event = sample_listen(&id, "skipped");
        event.ended_at = "2026-07-13T12:00:10Z".into();
        event.listened_seconds = 10.0;
        event.track_duration_seconds = Some(180.0);

        let result = record_listen_event(&mut conn, &event).unwrap();

        assert!(result.recorded);
        assert!(!result.counted);
        assert_eq!(result.play_count, 0);
        assert_eq!(result.last_played_at, "");
        assert_eq!(listen_event_count(&conn, &id), 1);

        let last_played_at: Option<String> = conn
            .query_row(
                "SELECT last_played_at FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(last_played_at.is_none());
    }

    #[test]
    fn listen_event_qualifies_at_threshold_boundaries() {
        let mut base = sample_listen(&TrackId::new(), "skipped");
        base.track_duration_seconds = Some(100.0);

        let mut under_seconds = base.clone();
        under_seconds.listened_seconds = 29.9;
        assert!(!listen_event_qualifies(&under_seconds));

        let mut at_seconds = base.clone();
        at_seconds.listened_seconds = 30.0;
        assert!(listen_event_qualifies(&at_seconds));

        // Under 30s and under 50% of duration.
        let mut under_ratio = base.clone();
        under_ratio.listened_seconds = 14.0;
        under_ratio.track_duration_seconds = Some(40.0);
        assert!(!listen_event_qualifies(&under_ratio));

        let mut at_ratio = base.clone();
        at_ratio.listened_seconds = 20.0;
        at_ratio.track_duration_seconds = Some(40.0);
        assert!(listen_event_qualifies(&at_ratio));

        let mut natural = base.clone();
        natural.completion = "natural_end".into();
        natural.listened_seconds = 1.0;
        natural.track_duration_seconds = Some(300.0);
        assert!(listen_event_qualifies(&natural));
    }

    #[test]
    fn skip_listen_event_recording_leaves_history_untouched() {
        let mut conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();
        record_listen_event(&mut conn, &sample_listen(&id, "natural_end")).unwrap();

        let result = skip_listen_event_recording(&conn, &id).unwrap();
        assert!(!result.recorded);
        assert!(!result.counted);
        assert_eq!(result.event_id, EventId::default());
        assert_eq!(result.play_count, 1);
        assert_eq!(listen_event_count(&conn, &id), 1);
    }

    #[test]
    fn clear_listen_events_all_resets_counters() {
        let mut conn = test_conn();
        let a = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();
        let b = save_track(&conn, &sample_input("/music/b.mp3"), MUSIC_SOURCE_ID).unwrap();
        record_listen_event(&mut conn, &sample_listen(&a, "natural_end")).unwrap();
        record_listen_event(&mut conn, &sample_listen(&b, "natural_end")).unwrap();

        let cleared = clear_listen_events(&conn, None).unwrap();
        assert_eq!(cleared.deleted_events, 2);
        assert!(cleared.reset_counters);
        assert_eq!(listen_event_count(&conn, &a), 0);
        assert_eq!(get_track_by_id(&conn, &a).unwrap().unwrap().play_count, 0);
        let last_played_at: Option<String> = conn
            .query_row(
                "SELECT last_played_at FROM tracks WHERE id = ?1",
                params![a],
                |row| row.get(0),
            )
            .unwrap();
        assert!(last_played_at.is_none());
    }

    #[test]
    fn clear_listen_events_within_hours_keeps_older_rows() {
        let mut conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();

        let mut old = sample_listen(&id, "natural_end");
        old.ended_at = "2020-01-01T00:00:00.000Z".into();
        record_listen_event(&mut conn, &old).unwrap();

        let mut recent = sample_listen(&id, "natural_end");
        recent.ended_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        record_listen_event(&mut conn, &recent).unwrap();

        assert_eq!(listen_event_count(&conn, &id), 2);
        let cleared = clear_listen_events(&conn, Some(24)).unwrap();
        assert_eq!(cleared.deleted_events, 1);
        assert!(!cleared.reset_counters);
        assert_eq!(listen_event_count(&conn, &id), 1);
        assert_eq!(get_track_by_id(&conn, &id).unwrap().unwrap().play_count, 2);

        let ended_at: String = conn
            .query_row(
                "SELECT ended_at FROM listen_events WHERE track_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(ended_at, "2020-01-01T00:00:00.000Z");
    }

    #[test]
    fn delete_track_cascades_listen_events() {
        let mut conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();
        record_listen_event(&mut conn, &sample_listen(&id, "natural_end")).unwrap();

        assert_eq!(listen_event_count(&conn, &id), 1);
        delete_track(&conn, &id).unwrap();
        assert_eq!(listen_event_count(&conn, &id), 0);
    }

    #[test]
    fn set_track_rating_persists_and_preserves_on_upsert() {
        let conn = test_conn();
        let path = "/music/rated.mp3";

        let id = save_track(&conn, &sample_input(path), MUSIC_SOURCE_ID).unwrap();
        assert_eq!(set_track_rating(&conn, &id, 128).unwrap(), 128);

        let rated = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(rated.rating, 128);

        let mut updated = sample_input(path);
        updated.title = "Renamed".into();
        save_track(&conn, &updated, MUSIC_SOURCE_ID).unwrap();

        let after_upsert = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(after_upsert.title, "Renamed");
        assert_eq!(after_upsert.rating, 128);
    }

    #[test]
    fn save_track_seeds_rating_on_first_import() {
        let conn = test_conn();
        let path = "/music/new-rated.mp3";

        let mut input = sample_input(path);
        input.rating = Some(204);
        let id = save_track(&conn, &input, MUSIC_SOURCE_ID).unwrap();

        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(track.rating, 204);
    }

    #[test]
    fn save_track_seeds_rating_on_reimport_when_unrated() {
        let conn = test_conn();
        let path = "/music/late-rated.mp3";

        let id = save_track(&conn, &sample_input(path), MUSIC_SOURCE_ID).unwrap();
        assert_eq!(get_track_by_id(&conn, &id).unwrap().unwrap().rating, 0);

        let mut updated = sample_input(path);
        updated.rating = Some(153);
        save_track(&conn, &updated, MUSIC_SOURCE_ID).unwrap();

        assert_eq!(get_track_by_id(&conn, &id).unwrap().unwrap().rating, 153);
    }

    #[test]
    fn save_track_does_not_overwrite_existing_rating_on_reimport() {
        let conn = test_conn();
        let path = "/music/keep-rating.mp3";

        let mut first = sample_input(path);
        first.rating = Some(128);
        let id = save_track(&conn, &first, MUSIC_SOURCE_ID).unwrap();
        set_track_rating(&conn, &id, 179).unwrap();

        let mut updated = sample_input(path);
        updated.rating = Some(255);
        save_track(&conn, &updated, MUSIC_SOURCE_ID).unwrap();

        assert_eq!(get_track_by_id(&conn, &id).unwrap().unwrap().rating, 179);
    }

    #[test]
    fn save_track_refresh_preserves_library_fields() {
        let mut conn = test_conn();
        let path = "/music/refresh.mp3";

        let id = save_track(&conn, &sample_input(path), MUSIC_SOURCE_ID).unwrap();
        record_listen_event(&mut conn, &sample_listen(&id, "natural_end")).unwrap();
        record_listen_event(&mut conn, &sample_listen(&id, "natural_end")).unwrap();
        set_track_rating(&conn, &id, 128).unwrap();

        let before = get_track_by_id(&conn, &id).unwrap().unwrap();
        let date_added = before.date_added.clone();
        assert_eq!(before.play_count, 2);
        assert_eq!(before.rating, 128);

        std::thread::sleep(std::time::Duration::from_millis(5));

        let mut refreshed = sample_input(path);
        refreshed.title = "Updated Title".into();
        refreshed.artist = Some("Updated Artist".into());
        refreshed.album = Some("Updated Album".into());
        refreshed.duration_seconds = Some(245.0);
        refreshed.sample_rate = Some(48_000);
        refreshed.bitrate = Some(320);
        refreshed.codec = Some("mp3".into());
        refreshed.rating = Some(255);
        save_track(&conn, &refreshed, MUSIC_SOURCE_ID).unwrap();

        let after = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(after.title, "Updated Title");
        assert_eq!(after.artist.as_deref(), Some("Updated Artist"));
        assert_eq!(after.album.as_deref(), Some("Updated Album"));
        assert_eq!(after.duration_seconds, Some(245.0));
        assert_eq!(after.sample_rate, Some(48_000));
        assert_eq!(after.bitrate, Some(320));
        assert_eq!(after.codec.as_deref(), Some("mp3"));
        assert_eq!(after.date_added, date_added);
        assert_eq!(after.play_count, 2);
        assert_eq!(after.last_played_at, before.last_played_at);
        assert_eq!(after.rating, 128);
    }

    const SAMPLE_RECORDING_MBID: &str = "550e8400-e29b-41d4-a716-446655440000";
    const SAMPLE_RELEASE_MBID: &str = "1b3ea5f0-3c5a-4f0a-9c0e-0c1d2e3f4a5b";
    const SAMPLE_ARTIST_MBID: &str = "a74b1b3a-d5ba-4d8a-b656-e59347b6780e";
    const SAMPLE_ALBUM_ARTIST_MBID: &str = "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d";

    fn sample_mbid_input(path: &str) -> TrackInput {
        let mut input = sample_input(path);
        input.recording_mbid = Some("550E8400-E29B-41D4-A716-446655440000".into());
        input.release_mbid = Some(SAMPLE_RELEASE_MBID.into());
        input.artist_mbids = vec![SAMPLE_ARTIST_MBID.to_uppercase(), "  ".into()];
        input.album_artist_mbids = vec![SAMPLE_ALBUM_ARTIST_MBID.into()];
        input
    }

    #[test]
    fn migrate_adds_mbid_columns_to_existing_tracks_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(
            "CREATE TABLE tracks (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              title TEXT NOT NULL,
              artist TEXT,
              album TEXT,
              album_artist TEXT,
              track_number INTEGER,
              total_tracks INTEGER,
              disc_number INTEGER,
              total_discs INTEGER,
              year INTEGER,
              genre TEXT,
              duration_seconds REAL,
              sample_rate INTEGER,
              bitrate INTEGER,
              codec TEXT,
              file_path TEXT NOT NULL UNIQUE,
              art_path TEXT,
              date_added TEXT NOT NULL,
              play_count INTEGER NOT NULL DEFAULT 0,
              last_played_at TEXT,
              rating INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();
        db_migrations::run(&conn, None).unwrap();

        let columns = db_migrations::table_columns(&conn, "tracks").unwrap();
        for name in [
            "recording_mbid",
            "release_mbid",
            "artist_mbids",
            "album_artist_mbids",
        ] {
            assert!(
                columns.iter().any(|c| c == name),
                "missing migrated column {name}"
            );
        }
    }

    #[test]
    fn save_track_round_trips_mbids() {
        let conn = test_conn();
        let id = save_track(
            &conn,
            &sample_mbid_input("/music/mbid.mp3"),
            MUSIC_SOURCE_ID,
        )
        .unwrap();
        let track = get_track_by_id(&conn, &id).unwrap().unwrap();

        assert_eq!(track.recording_mbid.as_deref(), Some(SAMPLE_RECORDING_MBID));
        assert_eq!(track.release_mbid.as_deref(), Some(SAMPLE_RELEASE_MBID));
        assert_eq!(track.artist_mbids, vec![SAMPLE_ARTIST_MBID.to_string()]);
        assert_eq!(
            track.album_artist_mbids,
            vec![SAMPLE_ALBUM_ARTIST_MBID.to_string()]
        );

        let artist_sql: Option<String> = conn
            .query_row(
                "SELECT artist_mbids FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            artist_sql.as_deref(),
            Some(r#"["a74b1b3a-d5ba-4d8a-b656-e59347b6780e"]"#)
        );
    }

    #[test]
    fn save_track_stores_empty_artist_mbids_as_null() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/no-mbid.mp3"), MUSIC_SOURCE_ID).unwrap();
        let artist_sql: Option<String> = conn
            .query_row(
                "SELECT artist_mbids FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        let album_artist_sql: Option<String> = conn
            .query_row(
                "SELECT album_artist_mbids FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(artist_sql, None);
        assert_eq!(album_artist_sql, None);
    }

    #[test]
    fn save_track_on_conflict_updates_mbid_columns() {
        let conn = test_conn();
        let path = "/music/conflict-mbid.mp3";
        let id = save_track(&conn, &sample_mbid_input(path), MUSIC_SOURCE_ID).unwrap();

        let mut updated = sample_input(path);
        updated.title = "Retagged".into();
        updated.recording_mbid = Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into());
        updated.release_mbid = None;
        updated.artist_mbids = vec![];
        updated.album_artist_mbids = vec!["CCCCCCCC-DDDD-EEEE-FFFF-000000000000".into()];
        save_track(&conn, &updated, MUSIC_SOURCE_ID).unwrap();

        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(track.title, "Retagged");
        assert_eq!(
            track.recording_mbid.as_deref(),
            Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
        assert_eq!(track.release_mbid, None);
        assert!(track.artist_mbids.is_empty());
        assert_eq!(
            track.album_artist_mbids,
            vec!["cccccccc-dddd-eeee-ffff-000000000000".to_string()]
        );

        let artist_sql: Option<String> = conn
            .query_row(
                "SELECT artist_mbids FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(artist_sql, None);
    }

    #[test]
    fn update_track_writes_mbids() {
        let conn = test_conn();
        let id = save_track(
            &conn,
            &sample_input("/music/update-mbid.mp3"),
            MUSIC_SOURCE_ID,
        )
        .unwrap();
        let existing = get_track_by_id(&conn, &id).unwrap().unwrap();

        update_track(
            &conn,
            &id,
            &TrackMetadataUpdate {
                title: existing.title.clone(),
                artist: existing.artist.clone(),
                album: existing.album.clone(),
                album_artist: existing.album_artist.clone(),
                track_number: existing.track_number,
                total_tracks: existing.total_tracks,
                disc_number: existing.disc_number,
                total_discs: existing.total_discs,
                year: existing.year,
                genre: existing.genre.clone(),
                art_path: existing.art_path.clone(),
                art_changed: false,
                lyrics: None,
                lyrics_changed: false,
                recording_mbid: Some(SAMPLE_RECORDING_MBID.into()),
                release_mbid: Some(SAMPLE_RELEASE_MBID.into()),
                artist_mbids: vec![SAMPLE_ARTIST_MBID.into()],
                album_artist_mbids: vec![SAMPLE_ALBUM_ARTIST_MBID.into()],
            },
            None,
            None,
        )
        .unwrap();

        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(track.recording_mbid.as_deref(), Some(SAMPLE_RECORDING_MBID));
        assert_eq!(track.release_mbid.as_deref(), Some(SAMPLE_RELEASE_MBID));
        assert_eq!(track.artist_mbids, vec![SAMPLE_ARTIST_MBID.to_string()]);
        assert_eq!(
            track.album_artist_mbids,
            vec![SAMPLE_ALBUM_ARTIST_MBID.to_string()]
        );
    }

    #[test]
    fn convert_replace_updates_path_preserving_id() {
        let conn = test_conn();
        let id = save_track(
            &conn,
            &sample_input("/music/album/track.flac"),
            MUSIC_SOURCE_ID,
        )
        .unwrap();
        let existing = get_track_by_id(&conn, &id).unwrap().unwrap();

        update_track(
            &conn,
            &id,
            &TrackMetadataUpdate {
                title: existing.title.clone(),
                artist: existing.artist.clone(),
                album: existing.album.clone(),
                album_artist: existing.album_artist.clone(),
                track_number: existing.track_number,
                total_tracks: existing.total_tracks,
                disc_number: existing.disc_number,
                total_discs: existing.total_discs,
                year: existing.year,
                genre: existing.genre.clone(),
                art_path: existing.art_path.clone(),
                art_changed: false,
                lyrics: None,
                lyrics_changed: false,
                recording_mbid: existing.recording_mbid.clone(),
                release_mbid: existing.release_mbid.clone(),
                artist_mbids: existing.artist_mbids.clone(),
                album_artist_mbids: existing.album_artist_mbids.clone(),
            },
            Some(&native_path("/music/album/track.m4a")),
            None,
        )
        .unwrap();

        let updated = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(updated.id, id);
        assert_eq!(updated.file_path, native_path("/music/album/track.m4a"));
    }

    #[test]
    fn convert_add_new_creates_row_with_distinct_file_path() {
        let conn = test_conn();
        save_track(
            &conn,
            &sample_input("/music/album/track.flac"),
            MUSIC_SOURCE_ID,
        )
        .unwrap();
        save_track(
            &conn,
            &sample_input("/music/album/track.m4a"),
            MUSIC_SOURCE_ID,
        )
        .unwrap();

        let tracks = get_all_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_ne!(tracks[0].file_path, tracks[1].file_path);
    }

    #[test]
    fn save_track_sets_source_on_insert_and_keeps_it_on_refresh() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/sub/a.mp3"), MUSIC_SOURCE_ID).unwrap();
        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(track.source_id, MUSIC_SOURCE_ID);
        assert_eq!(track.missing_since, None);

        conn.execute(
            "INSERT INTO sources (name, root_path, created_at) VALUES ('Sub', ?1, 'now')",
            [native_path("/music/sub")],
        )
        .unwrap();
        let sub = conn.last_insert_rowid();
        save_track(&conn, &sample_input("/music/sub/a.mp3"), sub).unwrap();
        assert_eq!(
            get_track_by_id(&conn, &id).unwrap().unwrap().source_id,
            MUSIC_SOURCE_ID
        );

        // A file outside every source has no row to go in.
        assert!(save_track(&conn, &sample_input("/elsewhere/b.mp3"), MUSIC_SOURCE_ID).is_err());

        // Only into a source whose folder holds the file.
        conn.execute(
            "INSERT INTO sources (name, root_path, created_at) VALUES ('Jazz', ?1, 'now')",
            [native_path("/jazz")],
        )
        .unwrap();
        assert!(set_track_source(&conn, &id, conn.last_insert_rowid()).is_err());
        set_track_source(&conn, &id, sub).unwrap();
        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(
            (track.source_id, track.file_path),
            (sub, native_path("/music/sub/a.mp3"))
        );
    }

    #[test]
    fn opening_a_new_library_gives_it_tracks_once() {
        let root = std::env::temp_dir().join(format!(
            "spiral-db-open-library-{}/Spiral Library",
            std::process::id()
        ));
        let db_path = root.join("Library.db");
        let tracks = crate::settings::media_folder_for_root(&root);

        let conn = open_library(&db_path).unwrap();
        let listed = sources::list_sources(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].root_path,
            Some(tracks.to_string_lossy().into_owned())
        );
        assert!(listed[0].import_target);
        drop(conn);

        let conn = open_library(&db_path).unwrap();
        assert_eq!(sources::list_sources(&conn).unwrap(), listed);
        drop(conn);
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn save_track_with_resolved_source_matches_import_location() {
        let dir = std::env::temp_dir().join(format!("spiral-db-source-{}", std::process::id()));
        let roots = LibraryRoots::for_library_root(&dir.join("Spiral Library"));
        let tracks = crate::settings::media_folder_for_root(&roots.library_root);
        std::fs::create_dir_all(&tracks).unwrap();
        let conn = test_conn();
        let tracks_id = sources::add_source(&conn, &roots, &tracks.to_string_lossy(), None)
            .unwrap()
            .id;

        let source = |path: &Path| sources::source_for_path(&conn, &roots, path).unwrap();
        // A copy import lands in the tracks folder; a file elsewhere has no source.
        let copied = tracks.join("A/a.mp3");
        let id = save_track(
            &conn,
            &sample_input(&copied.to_string_lossy()),
            source(&copied).unwrap(),
        )
        .unwrap();
        assert_eq!(
            get_track_by_id(&conn, &id).unwrap().unwrap().source_id,
            tracks_id
        );
        assert_eq!(source(&dir.join("Downloads/b.mp3")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample_lyrics(track_id: &TrackId, plain_text: &str) -> TrackLyricsRecord {
        TrackLyricsRecord {
            track_id: track_id.clone(),
            format: LyricsFormat::Plain,
            source: Some(LyricsSource::Manual),
            lines: plain_text
                .lines()
                .map(|line| LyricsLine {
                    text: line.to_string(),
                    start_ms: None,
                    end_ms: None,
                    words: None,
                })
                .collect(),
            plain_text: plain_text.to_string(),
            updated_at: Utc::now().to_rfc3339(),
        }
    }

    #[test]
    fn track_lyrics_round_trip() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/lyrics.mp3"), MUSIC_SOURCE_ID).unwrap();

        let record = sample_lyrics(&id, "Line one\nLine two");
        upsert_track_lyrics(&conn, &record).unwrap();

        let loaded = get_track_lyrics(&conn, &id).unwrap().unwrap();
        assert_eq!(loaded.track_id, id);
        assert_eq!(loaded.format, LyricsFormat::Plain);
        assert_eq!(loaded.source, Some(LyricsSource::Manual));
        assert_eq!(loaded.plain_text, "Line one\nLine two");
        assert_eq!(loaded.lines.len(), 2);
        assert_eq!(loaded.lines[0].text, "Line one");
        assert_eq!(loaded.lines[1].text, "Line two");
    }

    #[test]
    fn track_lyrics_instrumental_round_trip_and_track_format() {
        let conn = test_conn();
        let id = save_track(
            &conn,
            &sample_input("/music/instrumental.mp3"),
            MUSIC_SOURCE_ID,
        )
        .unwrap();

        let record = TrackLyricsRecord {
            track_id: id.clone(),
            format: LyricsFormat::Instrumental,
            source: Some(LyricsSource::Lrclib),
            lines: vec![],
            plain_text: String::new(),
            updated_at: Utc::now().to_rfc3339(),
        };
        upsert_track_lyrics(&conn, &record).unwrap();

        let loaded = get_track_lyrics(&conn, &id).unwrap().unwrap();
        assert_eq!(loaded.format, LyricsFormat::Instrumental);
        assert_eq!(loaded.source, Some(LyricsSource::Lrclib));
        assert!(loaded.plain_text.is_empty());

        let track = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(track.lyrics_format, Some(LyricsFormat::Instrumental));
    }

    #[test]
    fn track_lyrics_upsert_replaces_existing() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/lyrics.mp3"), MUSIC_SOURCE_ID).unwrap();

        upsert_track_lyrics(&conn, &sample_lyrics(&id, "First version")).unwrap();
        upsert_track_lyrics(&conn, &sample_lyrics(&id, "Second version")).unwrap();

        let loaded = get_track_lyrics(&conn, &id).unwrap().unwrap();
        assert_eq!(loaded.plain_text, "Second version");
    }

    #[test]
    fn delete_track_lyrics_removes_row() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/lyrics.mp3"), MUSIC_SOURCE_ID).unwrap();
        upsert_track_lyrics(&conn, &sample_lyrics(&id, "To delete")).unwrap();

        delete_track_lyrics(&conn, &id).unwrap();
        assert!(get_track_lyrics(&conn, &id).unwrap().is_none());
    }

    #[test]
    fn get_lyrics_for_track_ids_returns_batch_map() {
        let conn = test_conn();
        let a = save_track(&conn, &sample_input("/music/a.mp3"), MUSIC_SOURCE_ID).unwrap();
        let b = save_track(&conn, &sample_input("/music/b.mp3"), MUSIC_SOURCE_ID).unwrap();
        let c = save_track(&conn, &sample_input("/music/c.mp3"), MUSIC_SOURCE_ID).unwrap();

        upsert_track_lyrics(&conn, &sample_lyrics(&a, "Track A")).unwrap();
        upsert_track_lyrics(&conn, &sample_lyrics(&c, "Track C")).unwrap();

        let lyrics = get_lyrics_for_track_ids(&conn, &[a.clone(), b.clone(), c.clone()]).unwrap();
        assert_eq!(lyrics.len(), 2);
        assert_eq!(lyrics.get(&a).unwrap().plain_text, "Track A");
        assert_eq!(lyrics.get(&c).unwrap().plain_text, "Track C");
        assert!(!lyrics.contains_key(&b));
    }

    #[test]
    fn delete_track_cascades_lyrics() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/lyrics.mp3"), MUSIC_SOURCE_ID).unwrap();
        upsert_track_lyrics(&conn, &sample_lyrics(&id, "Cascade me")).unwrap();

        conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])
            .unwrap();
        assert!(get_track_lyrics(&conn, &id).unwrap().is_none());
    }

    #[test]
    fn persist_import_lyrics_upserts_when_present() {
        use crate::lyrics_normalize::{normalize_embedded_lyrics, persist_import_lyrics};
        use crate::lyrics_tags::{LyricsFormatHint, RawLyrics};

        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/song.mp3"), MUSIC_SOURCE_ID).unwrap();

        let input = normalize_embedded_lyrics(RawLyrics {
            text: "Embedded verse".to_string(),
            hint: LyricsFormatHint::Plain,
        });
        persist_import_lyrics(&conn, &id, &Some(input)).unwrap();

        let loaded = get_track_lyrics(&conn, &id).unwrap().unwrap();
        assert_eq!(loaded.plain_text, "Embedded verse");
        assert_eq!(loaded.source, Some(LyricsSource::Embedded));
    }

    #[test]
    fn persist_import_lyrics_skips_when_absent() {
        use crate::lyrics_normalize::persist_import_lyrics;

        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/song.mp3"), MUSIC_SOURCE_ID).unwrap();
        upsert_track_lyrics(&conn, &sample_lyrics(&id, "Existing")).unwrap();

        persist_import_lyrics(&conn, &id, &None).unwrap();

        let loaded = get_track_lyrics(&conn, &id).unwrap().unwrap();
        assert_eq!(loaded.plain_text, "Existing");
    }

    #[test]
    fn get_track_by_id_includes_lyrics_format_when_present() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/song.mp3"), MUSIC_SOURCE_ID).unwrap();

        let without_lyrics = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert!(without_lyrics.lyrics_format.is_none());

        upsert_track_lyrics(&conn, &sample_lyrics(&id, "Line one")).unwrap();

        let with_plain = get_track_by_id(&conn, &id).unwrap().unwrap();
        assert_eq!(with_plain.lyrics_format, Some(LyricsFormat::Plain));
    }

    #[test]
    fn tracks_carry_their_file_size_once_measured() {
        let conn = test_conn();
        let id = save_track(&conn, &sample_input("/music/song.mp3"), MUSIC_SOURCE_ID).unwrap();

        // -1 marks a size the scanner hasn't read yet.
        conn.execute(
            "UPDATE tracks SET file_size = -1 WHERE id = ?1",
            params![id],
        )
        .unwrap();
        assert_eq!(
            get_track_by_id(&conn, &id).unwrap().unwrap().file_size,
            None
        );

        conn.execute(
            "UPDATE tracks SET file_size = 5000000 WHERE id = ?1",
            params![id],
        )
        .unwrap();
        assert_eq!(
            get_track_by_id(&conn, &id).unwrap().unwrap().file_size,
            Some(5_000_000)
        );
        assert_eq!(get_all_tracks(&conn).unwrap()[0].file_size, Some(5_000_000));
    }

    /// A library database in a temp Spiral folder, opened as the app does.
    struct TempLibrary {
        root: std::path::PathBuf,
        conn: Connection,
        /// The Spiral folder's `Tracks` source.
        tracks: i64,
    }

    impl TempLibrary {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "spiral-db-{label}-{}-{}",
                std::process::id(),
                Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            let conn = open(&root.join("Library.db")).unwrap();
            let tracks =
                sources::create_managed_source(&conn, &LibraryRoots::for_library_root(&root))
                    .unwrap()
                    .id;
            Self { root, conn, tracks }
        }

        /// Add `<root>/<name>` as a source.
        fn add_source(&self, name: &str) -> i64 {
            let folder = self.root.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            sources::add_source(
                &self.conn,
                &LibraryRoots::for_library_root(&self.root),
                &folder.to_string_lossy(),
                None,
            )
            .unwrap()
            .id
        }

        fn location(&self, id: &TrackId) -> (i64, String) {
            self.conn
                .query_row(
                    "SELECT source_id, rel_path FROM tracks WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        }
    }

    impl Drop for TempLibrary {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn tracks_are_stored_relative_to_their_source_and_found_by_path() {
        let lib = TempLibrary::new("relative");
        let file = lib.root.join("Tracks").join("Artist").join("a.mp3");
        let path = file.to_string_lossy().into_owned();
        let id = save_track(&lib.conn, &sample_input(&path), lib.tracks).unwrap();
        assert_eq!(lib.location(&id), (lib.tracks, "Artist/a.mp3".into()));
        assert_eq!(
            get_track_by_id(&lib.conn, &id).unwrap().unwrap().file_path,
            path
        );
        assert_eq!(list_file_paths(&lib.conn).unwrap(), vec![path.clone()]);
        assert!(has_track_file_path(&lib.conn, &path).unwrap());
        assert_eq!(
            track_id_for_path(&lib.conn, &path).unwrap(),
            Some(id.clone())
        );

        // Saving the same file again refreshes the row, whatever source is asked for.
        let elsewhere = lib.add_source("Elsewhere");
        let again = save_track(&lib.conn, &sample_input(&path), elsewhere).unwrap();
        assert_eq!(again, id);
        assert_eq!(get_all_tracks(&lib.conn).unwrap().len(), 1);

        // A new row's file must be inside the source it is saved to.
        let loose = lib.root.join("Elsewhere").join("loose.mp3");
        let loose = loose.to_string_lossy();
        assert!(save_track(&lib.conn, &sample_input(&loose), lib.tracks).is_err());
        let other = save_track(&lib.conn, &sample_input(&loose), elsewhere).unwrap();
        assert_eq!(lib.location(&other), (elsewhere, "loose.mp3".into()));
        assert!(set_track_source(&lib.conn, &other, lib.tracks).is_err());
        assert_eq!(lib.location(&other), (elsewhere, "loose.mp3".into()));
    }

    #[test]
    fn update_track_follows_a_file_into_another_source() {
        let lib = TempLibrary::new("follow");
        let elsewhere = lib.add_source("Elsewhere");
        let loose = lib.root.join("Elsewhere").join("loose.mp3");
        let id = save_track(
            &lib.conn,
            &sample_input(&loose.to_string_lossy()),
            elsewhere,
        )
        .unwrap();
        let organized = lib.root.join("Tracks").join("A").join("b.mp3");
        update_track(
            &lib.conn,
            &id,
            &TrackMetadataUpdate {
                title: "Moved".into(),
                ..Default::default()
            },
            Some(&organized.to_string_lossy()),
            None,
        )
        .unwrap();
        assert_eq!(lib.location(&id), (lib.tracks, "A/b.mp3".into()));
        let track = get_track_by_id(&lib.conn, &id).unwrap().unwrap();
        assert_eq!(track.file_path, organized.to_string_lossy());
        assert_eq!(track.source_id, lib.tracks);

        // Never out of every source.
        let outside = std::env::temp_dir().join("spiral-outside/c.mp3");
        let err = update_track(
            &lib.conn,
            &id,
            &TrackMetadataUpdate::default(),
            Some(&outside.to_string_lossy()),
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains(sources::NO_SOURCE), "{err}");
        assert_eq!(lib.location(&id), (lib.tracks, "A/b.mp3".into()));
    }
}
