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
        image_directory: "Windows11IoTEnterpriseLTSC".into(),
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

#[test]
fn streamed_digest_matches_readback_without_second_source_read() {
    use sha2::{Digest, Sha256};
    let data = (0..10_000_003u32)
        .map(|n| (n % 251) as u8)
        .collect::<Vec<_>>();
    let mut destination = Vec::new();
    let digest = stream_digest(
        Cursor::new(data.clone()),
        data.len() as u64,
        |block, offset| {
            assert_eq!(offset, destination.len() as u64);
            destination.extend_from_slice(block);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(&data)));
    assert_eq!(
        read_digest(
            &mut Cursor::new(&destination),
            data.len() as u64,
            |_| Ok(())
        )
        .unwrap(),
        digest
    );
    destination[42] ^= 1;
    assert_ne!(
        read_digest(
            &mut Cursor::new(&destination),
            data.len() as u64,
            |_| Ok(())
        )
        .unwrap(),
        digest
    );
}

#[test]
fn digest_stream_errors_stop_processing() {
    assert!(stream_digest(Cursor::new(b"short"), 20, |_, _| Ok(())).is_err());
    assert!(stream_digest(Cursor::new(b"data"), 4, |_, _| Err("write failed".into())).is_err());
    assert!(read_digest(&mut Cursor::new(b"short"), 20, |_| Ok(())).is_err());
    assert!(read_digest(&mut Cursor::new(b"data"), 4, |_| Err("guard failed".into())).is_err());
}

#[test]
fn sparse_bundle_reconstructs_and_rejects_invalid_data() {
    use std::io::Read;
    let size = 1024 * 1024 + 3u64;
    let mut bundle = b"OSFSB001".to_vec();
    bundle.extend_from_slice(&size.to_le_bytes());
    bundle.push(0);
    bundle.extend_from_slice(&[1, 7, 8, 9]);
    let mut out = Vec::new();
    SparseReader::new(Cursor::new(bundle.clone()), size)
        .unwrap()
        .read_to_end(&mut out)
        .unwrap();
    assert_eq!(out.len(), size as usize);
    assert!(out[..1024 * 1024].iter().all(|b| *b == 0));
    assert_eq!(&out[1024 * 1024..], &[7, 8, 9]);
    bundle.push(42);
    assert!(SparseReader::new(Cursor::new(bundle.clone()), size)
        .unwrap()
        .read_to_end(&mut Vec::new())
        .is_err());
    assert!(SparseReader::new(Cursor::new(bundle), size + 1).is_err());
    let mut invalid = b"OSFSB001".to_vec();
    invalid.extend_from_slice(&1u64.to_le_bytes());
    invalid.push(3);
    assert!(SparseReader::new(Cursor::new(invalid), 1)
        .unwrap()
        .read_to_end(&mut Vec::new())
        .is_err());
}

#[test]
fn scheduled_check_requires_explicit_approval_and_matching_source_hash() {
    let digest = [0xabu8; 32];
    let hash = "ab".repeat(32);
    let msg = "Failed to open volume.\n Volume is scheduled for check.\n";
    assert!(scheduled_check_allowed(
        msg,
        true,
        Some(&hash),
        Some(digest)
    ));
    assert!(!scheduled_check_allowed(
        msg,
        false,
        Some(&hash),
        Some(digest)
    ));
    assert!(!scheduled_check_allowed(msg, true, None, Some(digest)));
    assert!(!scheduled_check_allowed(msg, true, Some(&hash), None));
    assert!(!scheduled_check_allowed(
        msg,
        true,
        Some(&"00".repeat(32)),
        Some(digest)
    ));
    assert!(!scheduled_check_allowed(
        "The NTFS partition is hibernated.",
        true,
        Some(&hash),
        Some(digest)
    ));
    assert!(!scheduled_check_allowed(
        "Volume is scheduled for check. Corrupt",
        true,
        Some(&hash),
        Some(digest)
    ));
}
