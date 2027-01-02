//! Spiral's listening rules, shared by the host and every client: what counts as a play, and the
//! play counts and popularity scores derived from a log of listens.
//!
//! Everything here is pure. Callers read the log and pass the current time in, so the same
//! listens give the same answer on every device. `tests/spec.json` holds the rules as cases.
//!
//! # Popularity
//!
//! Popularity answers one question, "how much has this track been listened to, weighting recent
//! listens more", and leaves everything else (album and artist roll-ups, ranking, normalization)
//! to callers. A track's score is the sum over its listens of
//! `weight(listen) * 0.5^(age_days / half_life_days)`:
//!
//! - a completed listen weighs 1.0;
//! - a listen that counted as a play but was cut short weighs `listened / duration`, clamped to
//!   `[0.5, 1.0]` (0.5 when the duration is unknown);
//! - a short listen that ended in a skip weighs `-skip_penalty`;
//! - anything else (a brief interruption) weighs nothing.
//!
//! Repeats are damped so one track on loop can't dominate: within one UTC day the n-th positive
//! listen of a track is scaled by `repeat_falloff^(n - 1)`. The final score is floored at zero.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A listen this long counts as a play, however long the track is.
pub const QUALIFY_SECONDS: f64 = 30.0;
/// A listen to this much of the track counts as a play.
pub const QUALIFY_RATIO: f64 = 0.5;

/// `completion` of a listen that reached the end of the track.
pub const NATURAL_END: &str = "natural_end";
/// `completion` of a listen the user skipped out of.
pub const SKIPPED: &str = "skipped";
/// `completion` of a listen that stopped for another reason, such as the app closing.
pub const INTERRUPTED: &str = "interrupted";

const MS_PER_DAY: i64 = 86_400_000;

/// The fields of a stored listen that these rules need.
#[derive(Debug, Clone, PartialEq)]
pub struct Listen {
    /// Orders listens that ended at the same moment, so every device adds them up alike.
    pub id: String,
    pub track_id: String,
    /// Unix milliseconds (see [`parse_time_ms`]).
    pub ended_at_ms: i64,
    pub listened_seconds: f64,
    pub track_duration_seconds: Option<f64>,
    /// [`NATURAL_END`], [`SKIPPED`] or another reason, such as `interrupted`.
    pub completion: String,
}

/// Whether a listen counts as a play: it reached the end, lasted [`QUALIFY_SECONDS`], or covered
/// [`QUALIFY_RATIO`] of a track of known length.
pub fn qualifies(
    completion: &str,
    listened_seconds: f64,
    track_duration_seconds: Option<f64>,
) -> bool {
    completion == NATURAL_END
        || listened_seconds >= QUALIFY_SECONDS
        || track_duration_seconds
            .is_some_and(|duration| duration > 0.0 && listened_seconds >= duration * QUALIFY_RATIO)
}

/// How often a track was played, and when last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayStats {
    pub play_count: u32,
    /// When its latest play ended, in Unix milliseconds.
    pub last_played_at_ms: i64,
}

/// Play counts per track. A track without a play is absent. The order of `listens` doesn't
/// matter, so one that arrives late from another device counts like any other.
pub fn play_stats<'a>(listens: impl IntoIterator<Item = &'a Listen>) -> HashMap<String, PlayStats> {
    let mut stats: HashMap<String, PlayStats> = HashMap::new();
    for listen in listens {
        if !qualifies(
            &listen.completion,
            listen.listened_seconds,
            listen.track_duration_seconds,
        ) {
            continue;
        }
        stats
            .entry(listen.track_id.clone())
            .and_modify(|s| {
                s.play_count = s.play_count.saturating_add(1);
                s.last_played_at_ms = s.last_played_at_ms.max(listen.ended_at_ms);
            })
            .or_insert(PlayStats {
                play_count: 1,
                last_played_at_ms: listen.ended_at_ms,
            });
    }
    stats
}

/// Tunables for [`popularity`]. Every field has a default, so callers send only what they want to
/// change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PopularityParams {
    /// Days for a listen's weight to halve. `None` disables decay (all-time totals).
    pub half_life_days: Option<f64>,
    /// Ignore listens older than this many days. `None` considers all history.
    pub window_days: Option<f64>,
    /// Weight subtracted for a short listen that ended in a skip. `0.0` ignores skips.
    pub skip_penalty: f64,
    /// Multiplier applied to each further positive listen of the same track on the same UTC day.
    /// `1.0` turns damping off.
    pub repeat_falloff: f64,
}

impl Default for PopularityParams {
    fn default() -> Self {
        Self {
            half_life_days: Some(90.0),
            window_days: None,
            skip_penalty: 0.25,
            repeat_falloff: 0.5,
        }
    }
}

impl PopularityParams {
    /// How much a listen that ended at `ended_at_ms` still weighs at `now_ms`, from 0 to 1. 0 for
    /// one outside the window; a listen from the future counts as new.
    pub fn recency(&self, ended_at_ms: i64, now_ms: i64) -> f64 {
        let age_days = now_ms.saturating_sub(ended_at_ms) as f64 / MS_PER_DAY as f64;
        if self.window_days.is_some_and(|window| age_days > window) {
            return 0.0;
        }
        match self.half_life_days {
            Some(half_life) if half_life > 0.0 => 0.5_f64.powf(age_days.max(0.0) / half_life),
            _ => 1.0,
        }
    }
}

/// One listen's weight before decay and damping. See the module docs for the rules.
pub fn listen_weight(listen: &Listen, skip_penalty: f64) -> f64 {
    if listen.completion == NATURAL_END {
        return 1.0;
    }
    if qualifies(
        &listen.completion,
        listen.listened_seconds,
        listen.track_duration_seconds,
    ) {
        return match listen.track_duration_seconds {
            Some(duration) if duration > 0.0 => {
                (listen.listened_seconds / duration).clamp(0.5, 1.0)
            }
            _ => 0.5,
        };
    }
    if listen.completion == SKIPPED {
        return -skip_penalty;
    }
    0.0
}

/// Scores every track with a listen in the window, as of `now_ms`. Scores are 0 or more; treat an
/// absent track as 0. The order of `listens` doesn't matter.
pub fn popularity(
    mut listens: Vec<Listen>,
    now_ms: i64,
    params: &PopularityParams,
) -> HashMap<String, f64> {
    listens.sort_by(|a, b| {
        a.ended_at_ms
            .cmp(&b.ended_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut totals: HashMap<String, f64> = HashMap::new();
    let mut positives_today: HashMap<(String, i64), i32> = HashMap::new();
    for listen in listens {
        let recency = params.recency(listen.ended_at_ms, now_ms);
        if recency == 0.0 {
            continue;
        }
        let mut weight = listen_weight(&listen, params.skip_penalty);
        if weight > 0.0 {
            let day = listen.ended_at_ms.div_euclid(MS_PER_DAY);
            let seen = positives_today
                .entry((listen.track_id.clone(), day))
                .or_insert(0);
            weight *= params.repeat_falloff.powi(*seen);
            *seen = seen.saturating_add(1);
        }
        *totals.entry(listen.track_id).or_insert(0.0) += weight * recency;
    }
    for score in totals.values_mut() {
        *score = score.max(0.0);
    }
    totals
}

/// An RFC 3339 timestamp as Unix milliseconds, or `None` when it isn't one.
pub fn parse_time_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// Unix milliseconds as listens store time: RFC 3339 in UTC with milliseconds and a `Z`, so
/// stored timestamps sort as text. `None` for a time outside the calendar.
pub fn format_time_ms(ms: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Millis, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_trip_as_utc_milliseconds() {
        let ms = parse_time_ms("2026-07-13T14:03:00.25+02:00").unwrap();
        let text = format_time_ms(ms).unwrap();
        assert_eq!(text, "2026-07-13T12:03:00.250Z");
        assert_eq!(parse_time_ms(&text), Some(ms));
        assert_eq!(parse_time_ms("not a date"), None);
        assert_eq!(format_time_ms(i64::MAX), None);
    }

    #[test]
    fn listens_before_1970_fall_on_their_own_day() {
        let listen = |id: &str, ended_at_ms| Listen {
            id: id.into(),
            track_id: "t".into(),
            ended_at_ms,
            listened_seconds: 200.0,
            track_duration_seconds: Some(200.0),
            completion: NATURAL_END.into(),
        };
        let params = PopularityParams {
            half_life_days: None,
            ..PopularityParams::default()
        };
        // Either side of midnight: no damping.
        let scores = popularity(vec![listen("a", -1), listen("b", 1)], 2, &params);
        assert_eq!(scores["t"], 2.0);
    }
}
