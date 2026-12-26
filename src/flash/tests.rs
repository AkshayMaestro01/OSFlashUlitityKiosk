use super::*;
use std::io::Cursor;

#[test]
fn streams_detect_short_input_and_mismatch() {
    let mut source = Cursor::new(b"abcdef");
    let mut dest = Vec::new();
    copy_exact(&mut source, &mut dest, 6, |_| {}).unwrap();
    assert_eq!(dest, b"abcdef");
    assert!(copy_exact(&mut Cursor::new(b"a"), &mut Vec::new(), 2, |_| {}).is_err());
    assert!(compare_exact(
        &mut Cursor::new(b"abc"),
        &mut Cursor::new(b"abd"),
        3,
        |_| {}
    )
    .is_err());
}
struct Mock {
    calls: Vec<Stage>,
    fail: Option<Stage>,
    journal_fail: Option<Stage>,
}
impl Backend for Mock {
    fn checkpoint(&mut self, s: Stage, _: bool, _: Option<&str>) -> Result<(), String> {
        if self.journal_fail == Some(s) {
            Err("journal failure".into())
        } else {
            Ok(())
        }
    }
    fn perform(&mut self, s: Stage, _: &dyn Fn(Progress)) -> Result<(), String> {
        self.calls.push(s);
        if self.fail == Some(s) {
            Err("failure".into())
        } else {
            Ok(())
        }
    }
}
#[test]
fn failed_stage_stops_dependents() {
    let mut m = Mock {
        calls: vec![],
        fail: Some(Stage::VerifyingRawImage),
        journal_fail: None,
    };
    let r = execute(&mut m, &|_| {});
    assert!(r.modified);
    assert_eq!(r.stage, Stage::Failed);
    assert_eq!(m.calls.last(), Some(&Stage::VerifyingRawImage));
    assert!(!m.calls.contains(&Stage::RepairingGpt));
}
#[test]
fn journal_failure_before_write_blocks_execution() {
    let mut m = Mock {
        calls: vec![],
        fail: None,
        journal_fail: Some(Stage::PreparingTarget),
    };
    let r = execute(&mut m, &|_| {});
    assert!(!r.modified);
    assert!(m.calls.is_empty());
}
#[test]
fn complete_requires_all_stages_and_journal() {
    let mut m = Mock {
        calls: vec![],
        fail: None,
        journal_fail: None,
    };
    assert_eq!(execute(&mut m, &|_| {}).stage, Stage::Completed);
    assert_eq!(m.calls, STAGES);
    m.journal_fail = Some(Stage::Completed);
    assert_eq!(execute(&mut m, &|_| {}).stage, Stage::Failed);
}
#[test]
fn unconfirmed_and_failed_reports_never_authorize() {
    use crate::disk::Disk;
    use crate::validation::{Mode, Report};
    let disk = Disk {
        path: "/dev/test".into(),
        kernel: "test".into(),
        major_minor: "8:0".into(),
        model: "test".into(),
        serial: "test".into(),
        wwn: String::new(),
        bytes: 0,
        kind: "disk".into(),
        transport: "sata".into(),
        logical: 512,
        physical: 512,
        readonly: false,
        raid_uuid: String::new(),
    };
    let r = Report {
        id: "test".into(),
        timestamp: 0,
        os: String::new(),
        source: String::new(),
        target: disk,
        mode: Mode::Quick,
        controller: String::new(),
        raid: String::new(),
        boot: String::new(),
        checks: vec![],
        plan: None,
        source_stamp: None,
        data_mode: None,
        commands: vec![],
        complete: false,
    };
    assert!(authorize(false, &r, &r).is_err());
    assert!(authorize(true, &r, &r).is_err());
}

#[test]
fn every_stage_failure_stops_later_stages() {
    for (index, stage) in STAGES.iter().copied().enumerate() {
        let mut backend = Mock {
            calls: vec![],
            fail: Some(stage),
            journal_fail: None,
        };
        let outcome = execute(&mut backend, &|_| {});
        assert_eq!(outcome.stage, Stage::Failed);
        assert_eq!(backend.calls, STAGES[..=index]);
    }
}

#[test]
fn every_stage_requires_a_durable_checkpoint() {
    for (index, stage) in STAGES.iter().copied().enumerate() {
        let mut backend = Mock {
            calls: vec![],
            fail: None,
            journal_fail: Some(stage),
        };
        let outcome = execute(&mut backend, &|_| {});
        assert_eq!(outcome.stage, Stage::Failed);
        assert_eq!(backend.calls, STAGES[..index]);
    }
}
