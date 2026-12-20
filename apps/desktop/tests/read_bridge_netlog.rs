//! Unit checks for Chromium netlog capture diagnostics (V11).

#![cfg(windows)]

#[path = "read_bridge/netlog.rs"]
mod netlog;

use netlog::{read_snapshot, NetLog, NetLogCaptureState, NetLogFileSnapshot};

#[test]
fn read_classifies_missing_file_as_absent() {
    let path = std::env::temp_dir().join(format!(
        "apollo-netlog-missing-{}.json",
        uuid::Uuid::new_v4()
    ));
    let _ = std::fs::remove_file(&path);
    let snapshot = read_snapshot(&path);
    assert_eq!(snapshot, NetLogFileSnapshot::Absent);
    assert_eq!(
        NetLogCaptureState::diagnose_snapshot(&snapshot, 42),
        NetLogCaptureState::Absent
    );
}

#[test]
fn read_classifies_zero_byte_file_as_empty() {
    let dir = std::env::temp_dir().join(format!("apollo-netlog-{}/", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("empty.json");
    std::fs::File::create(&path).unwrap();
    let snapshot = read_snapshot(&path);
    assert_eq!(snapshot, NetLogFileSnapshot::Empty);
    assert_eq!(
        NetLogCaptureState::diagnose_snapshot(&snapshot, 7),
        NetLogCaptureState::Empty
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_classifies_invalid_utf8_as_unreadable() {
    let dir = std::env::temp_dir().join(format!("apollo-netlog-{}/", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("binary.json");
    std::fs::write(&path, [0xff, 0xfe, b'x']).unwrap();
    let snapshot = read_snapshot(&path);
    assert_eq!(snapshot, NetLogFileSnapshot::Unreadable);
    assert_eq!(
        NetLogCaptureState::diagnose_snapshot(&snapshot, 1),
        NetLogCaptureState::Unreadable
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn parse_requires_constants_header_in_read_text() {
    assert!(NetLog::parse("not json\n").is_none());
    let snapshot = NetLogFileSnapshot::Text("{\"events\":[]}\n".into());
    assert_eq!(
        NetLogCaptureState::diagnose_snapshot(&snapshot, 1),
        NetLogCaptureState::MalformedConstants
    );
}

#[test]
fn missing_marker_diagnostic_includes_marker_and_hosts() {
    let state = NetLogCaptureState::MissingEndMarker {
        bytes: 4_096,
        events: 12,
        hosts: vec!["apollo-v11-probe.localhost:1234".into()],
        marker: ":4242".into(),
    };
    let msg = state.to_string();
    assert!(msg.contains(":4242"));
    assert!(msg.contains("apollo-v11-probe.localhost:1234"));
    assert!(msg.contains("12 events"));
}

#[test]
fn capture_unavailable_fails_closed_within_bounded_timeout() {
    let path = std::env::temp_dir().join(format!(
        "apollo-netlog-unavailable-{}.json",
        uuid::Uuid::new_v4()
    ));
    let _ = std::fs::remove_file(&path);
    let err = NetLog::try_read_within(&path, 5555, std::time::Duration::from_millis(50))
        .err()
        .expect("missing capture must fail");
    assert!(err.contains("absent"), "{err}");
    assert!(err.contains(":5555"), "{err}");
}
