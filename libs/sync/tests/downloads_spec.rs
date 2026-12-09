//! Runs `downloads_spec.json`, the offline download rules as cases. See its
//! `about`.

use serde::Deserialize;
use spiral_sync::{wanted_set, DownloadPlan, HeldSet, HeldTrack, PlanEdit};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[allow(dead_code)]
    about: Vec<String>,
    wanted: Vec<WantedCase>,
    merge: Vec<MergeCase>,
    orders: Vec<OrderCase>,
    hash: Vec<HashCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderCase {
    name: String,
    #[allow(dead_code)]
    about: String,
    #[serde(default)]
    plan: DownloadPlan,
    held: Vec<(String, String)>,
    edits: Vec<PlanEdit>,
    catalog: Vec<String>,
    wanted: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WantedCase {
    name: String,
    #[allow(dead_code)]
    about: String,
    plan: DownloadPlan,
    catalog: Vec<String>,
    wanted: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCase {
    name: String,
    #[allow(dead_code)]
    about: String,
    #[serde(default)]
    plan: DownloadPlan,
    held: Vec<(String, String)>,
    edits: Vec<PlanEdit>,
    expect: DownloadPlan,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HashCase {
    name: String,
    #[allow(dead_code)]
    about: String,
    held: Vec<(String, String)>,
    hash: String,
}

fn spec() -> Spec {
    serde_json::from_str(include_str!("downloads_spec.json")).expect("downloads_spec.json parses")
}

fn held(pairs: &[(String, String)]) -> HeldSet {
    pairs
        .iter()
        .map(|(track_id, audio_version)| HeldTrack {
            track_id: track_id.clone(),
            audio_version: audio_version.clone(),
        })
        .collect()
}

#[test]
fn wanted_sets() {
    for case in spec().wanted {
        let got = wanted_set(&case.plan, case.catalog.iter().map(String::as_str));
        let expected: BTreeSet<&str> = case.wanted.iter().map(String::as_str).collect();
        assert_eq!(got, expected, "{}", case.name);
    }
}

#[test]
fn plan_merges() {
    for case in spec().merge {
        let mut plan = case.plan.clone();
        plan.apply_all(&case.edits, &held(&case.held));
        assert_eq!(plan, case.expect, "{}", case.name);
    }
}

/// Every order of `0..n`.
fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![vec![]];
    }
    let mut out = Vec::new();
    for rest in permutations(n - 1) {
        for at in 0..=rest.len() {
            let mut p = rest.clone();
            p.insert(at, n - 1);
            out.push(p);
        }
    }
    out
}

#[test]
fn arrival_order_does_not_matter() {
    for case in spec().orders {
        let held = held(&case.held);
        let expected: BTreeSet<&str> = case.wanted.iter().map(String::as_str).collect();
        let mut first: Option<DownloadPlan> = None;
        for order in permutations(case.edits.len()) {
            let mut plan = case.plan.clone();
            plan.apply_all(order.iter().map(|&i| &case.edits[i]), &held);
            let wanted = wanted_set(&plan, case.catalog.iter().map(String::as_str));
            assert_eq!(wanted, expected, "{} in order {order:?}", case.name);
            match &first {
                None => first = Some(plan),
                Some(first) => assert_eq!(&plan, first, "{} in order {order:?}", case.name),
            }
        }
    }
}

#[test]
fn held_set_hashes() {
    for case in spec().hash {
        assert_eq!(held(&case.held).hash(), case.hash, "{}", case.name);
    }
}

#[test]
fn case_names_are_unique() {
    let spec = spec();
    let names: Vec<&str> = spec
        .wanted
        .iter()
        .map(|c| c.name.as_str())
        .chain(spec.merge.iter().map(|c| c.name.as_str()))
        .chain(spec.orders.iter().map(|c| c.name.as_str()))
        .chain(spec.hash.iter().map(|c| c.name.as_str()))
        .collect();
    let unique: BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(unique.len(), names.len());
}
