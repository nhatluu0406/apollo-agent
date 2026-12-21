#![cfg(windows)]

//! V10: one Desktop and one runner per root.

mod common;

use std::path::Path;

use common::native::{processes_under, Desktop};
use common::{stage_portable_bundle, TestDir};

fn running(dir: &Path, image: &str) -> usize {
    processes_under(dir)
        .iter()
        .filter(|(_, path)| path.ends_with(image))
        .count()
}

#[test]
fn v10_concurrent_launches_open_one_window_on_one_runner() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);

    let pair = [
        Desktop::start(&bundle, dir.path()),
        Desktop::start(&bundle, dir.path()),
    ];
    let records = [pair[0].record(), pair[1].record()];
    let winner = records
        .iter()
        .position(|record| record["window"] == "ready")
        .unwrap_or_else(|| panic!("no window opened: {records:?}"));
    let [first, second] = pair;
    let (mut open, mut refused) = if winner == 0 {
        (first, second)
    } else {
        (second, first)
    };
    let loser = &records[1 - winner];
    assert_eq!(loser["error"]["code"], "desktop_already_open", "{loser}");
    assert_eq!(
        loser["error"]["message"],
        "Apollo is already open for this data folder."
    );

    assert_eq!(refused.close(), 3);
    assert_eq!(running(dir.path(), "apollo.exe"), 1);
    assert_eq!(running(dir.path(), "apollo-runner.exe"), 1);
    assert_eq!(open.visible_windows().len(), 1);

    // A later launch is refused too, with a dialog as its only window.
    let mut late = Desktop::start(&bundle, dir.path());
    assert_eq!(late.refused(), "desktop_already_open");
    assert_eq!(late.close(), 3);
    assert_eq!(running(dir.path(), "apollo-runner.exe"), 1);

    // A bundle with its own root is independent.
    let other_bundle = dir.path().join("other");
    stage_portable_bundle(&other_bundle);
    let mut other = Desktop::start(&other_bundle, dir.path());
    assert_ne!(
        other.ready()["attach"]["profile_id"],
        records[winner]["attach"]["profile_id"]
    );
    assert_eq!(other.close(), 0);

    // The lock ends with its process.
    assert_eq!(open.close(), 0);
    let mut reopened = Desktop::start(&bundle, dir.path());
    assert_eq!(
        reopened.ready()["attach"]["instance_id"],
        records[winner]["attach"]["instance_id"]
    );
    assert_eq!(reopened.close(), 0);
}
