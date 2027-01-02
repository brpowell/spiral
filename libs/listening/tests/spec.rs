//! Runs `spec.json`, the listening rules as cases. See its `about`.

use serde::Deserialize;
use spiral_listening::{
    format_time_ms, parse_time_ms, play_stats, popularity, qualifies, Listen, PopularityParams,
};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[allow(dead_code)]
    about: Vec<String>,
    now: String,
    qualifies: Vec<QualifyCase>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QualifyCase {
    listened: f64,
    duration: Option<f64>,
    completion: String,
    expect: bool,
    why: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    params: PopularityParams,
    listens: Vec<(String, String, String, f64, Option<f64>, String)>,
    scores: BTreeMap<String, f64>,
    plays: BTreeMap<String, (u32, String)>,
}

fn spec() -> Spec {
    serde_json::from_str(include_str!("spec.json")).expect("spec.json")
}

#[test]
fn what_counts_as_a_play() {
    for case in spec().qualifies {
        assert_eq!(
            qualifies(&case.completion, case.listened, case.duration),
            case.expect,
            "{}",
            case.why
        );
    }
}

#[test]
fn scores_and_play_counts() {
    let spec = spec();
    let now = parse_time_ms(&spec.now).expect("now");
    for case in spec.cases {
        let mut listens: Vec<Listen> = case
            .listens
            .into_iter()
            .map(
                |(id, track_id, ended_at, listened, duration, completion)| Listen {
                    id,
                    track_id,
                    ended_at_ms: parse_time_ms(&ended_at).expect("ended_at"),
                    listened_seconds: listened,
                    track_duration_seconds: duration,
                    completion,
                },
            )
            .collect();
        for order in ["as listed", "reversed"] {
            let name = format!("{} ({order})", case.name);
            let scores: BTreeMap<String, f64> = popularity(listens.clone(), now, &case.params)
                .into_iter()
                .filter(|(_, score)| *score > 0.0)
                .collect();
            assert_eq!(
                scores.keys().collect::<Vec<_>>(),
                case.scores.keys().collect::<Vec<_>>(),
                "{name}"
            );
            for (track, expected) in &case.scores {
                let score = scores[track];
                assert!(
                    (score - expected).abs() < 1e-6,
                    "{name}: {track} scored {score}, not {expected}"
                );
            }
            let plays: BTreeMap<String, (u32, String)> = play_stats(&listens)
                .into_iter()
                .map(|(track, stats)| {
                    let last = format_time_ms(stats.last_played_at_ms).expect("last played");
                    (track, (stats.play_count, last))
                })
                .collect();
            assert_eq!(plays, case.plays, "{name}");
            listens.reverse();
        }
    }
}
