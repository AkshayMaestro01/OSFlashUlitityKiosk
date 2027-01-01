use super::*;
use crate::{
    command_runner::Output,
    disk::{Node, Topology},
    partition_plan,
};
use std::{
    collections::{BTreeSet, VecDeque},
    path::PathBuf,
    sync::atomic::AtomicUsize,
};

struct Mock(Mutex<VecDeque<Result<Output, String>>>);
impl Mock {
    fn new(outputs: Vec<Result<Output, String>>) -> Self {
        Self(Mutex::new(outputs.into()))
    }
}
impl Runner for Mock {
    fn run(&self, _: &str, _: &[String], _: Duration) -> Result<Output, String> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("unexpected command".into()))
    }
}
fn out(s: &str) -> Result<Output, String> {
    Ok(Output {
        stdout: s.into(),
        stderr: String::new(),
        code: Some(0),
    })
}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "osflash-test-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        let dir = p.join("OSImages/Windows11IoTEnterpriseLTSC");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            include_str!("../../examples/Windows11IoTEnterpriseLTSC/manifest.json"),
        )
        .unwrap();
        Self(p)
    }
    fn image(&self) -> Image {
        image_catalog::load(&self.0).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn disk() -> Disk {
    Disk {
        path: "/dev/testdisk".into(),
        kernel: "testdisk".into(),
        major_minor: "8:0".into(),
        model: "SATA".into(),
        serial: "serial1".into(),
        wwn: String::new(),
        bytes: 500061700096,
        kind: "disk".into(),
        transport: "sata".into(),
        logical: 512,
        physical: 4096,
        readonly: false,
        raid_uuid: String::new(),
    }
}
fn node(d: Disk, parents: &[&str], mounts: &[&str], fs: &str) -> Node {
    Node {
        disk: d,
        parents: parents.iter().map(|s| (*s).into()).collect(),
        mounts: mounts.iter().map(|s| (*s).into()).collect(),
        fs: fs.into(),
    }
}
fn topology(d: Disk) -> Topology {
    let mut t = Topology::new();
    t.insert(d.path.clone(), node(d, &[], &[], ""));
    t
}
fn passes_report() -> Report {
    Report {
        id: "test".into(),
        timestamp: 0,
        os: "test".into(),
        source: String::new(),
        image_directory: "Windows11IoTEnterpriseLTSC".into(),
        target: disk(),
        mode: Mode::Quick,
        controller: String::new(),
        raid: String::new(),
        boot: String::new(),
        plan: Some({
            let f = Fixture::new();
            let i = f.image();
            partition_plan::plan(disk().bytes, 512, i.raw_bytes, &i.partitions, &i.policy).unwrap()
        }),
        source_stamp: None,
        data_mode: Some(partition_plan::DataMode::CreateEmpty),
        commands: Vec::new(),
        complete: true,
        checks: [
            "root",
            "arch",
            "uefi",
            "tools",
            "memory",
            "tmp",
            "manifest",
            "mount",
            "raw-file",
            "backup-file",
            "gpt",
            "ntfsclone",
            "sha-data",
            "identity",
            "protection",
            "block",
            "use",
            "signatures",
            "raid",
            "controller",
            "plan",
        ]
        .into_iter()
        .map(|id| Check {
            id: id.into(),
            title: "a".into(),
            category: "test".into(),
            mandatory: !matches!(id, "backup-file" | "ntfsclone" | "sha-data"),
            status: if matches!(id, "backup-file" | "ntfsclone" | "sha-data") {
                Status::Skipped
            } else {
                Status::Passed
            },
            description: String::new(),
            expected: String::new(),
            actual: String::new(),
            reason: if matches!(id, "backup-file" | "ntfsclone" | "sha-data") {
                "Not required by selected Data provisioning mode".into()
            } else {
                String::new()
            },
            millis: 0,
        })
        .collect(),
    }
}

#[test]
fn valid_sata_controller() {
    let f = Fixture::new();
    assert!(controller_policy("8086:1234", "010601", &disk(), &f.image()).is_ok());
}
#[test]
fn hardware_raid_without_md() {
    let f = Fixture::new();
    let mut d = disk();
    d.model = "H/W RAID1".into();
    assert!(controller_policy("1234:5678", "010601", &d, &f.image()).is_ok());
    assert!(raid(&Mock::new(vec![]), &d).is_ok());
}
#[test]
fn approved_nvme() {
    let f = Fixture::new();
    let mut image = f.image();
    image.approved_ids.push("1234:5678".into());
    image.drivers.push("test-driver".into());
    image
        .controller_drivers
        .insert("1234:5678".into(), vec!["test-driver".into()]);
    assert!(controller_policy("1234:5678", "010802", &disk(), &image).is_ok());
    assert!(controller_policy("9999:1111", "010802", &disk(), &image).is_err());
}
#[test]
fn rst_requires_approval() {
    let f = Fixture::new();
    let mut image = f.image();
    let mut d = disk();
    d.kind = "raid1".into();
    assert!(controller_policy("8086:A77F", "010400", &d, &image).is_err());
    image.approved_ids.push("8086:1111".into());
    image.drivers.push("test-driver".into());
    image
        .controller_drivers
        .insert("8086:1111".into(), vec!["test-driver".into()]);
    assert!(controller_policy("8086:1111", "010400", &d, &image).is_ok());
}
#[test]
fn raid_health() {
    assert!(raid_state("raid1", "0", "idle", "clean", "2", 2).is_ok());
    for (level, degraded, sync, state, expected, count) in [
        ("raid0", "0", "idle", "clean", "2", 2),
        ("raid1", "1", "idle", "clean", "2", 1),
        ("raid1", "0", "recover", "active", "2", 2),
        ("raid1", "0", "resync", "clean", "2", 2),
        ("raid1", "0", "idle", "inactive", "2", 2),
        ("raid1", "0", "idle", "clean", "2", 1),
        ("raid1", "0", "idle", "unknown", "2", 2),
    ] {
        assert!(raid_state(level, degraded, sync, state, expected, count).is_err());
    }
}
#[test]
fn identity_disconnected_or_changed() {
    let d = disk();
    let r = Mock::new(vec![]);
    assert!(disk::verify_identity(&r, &topology(d.clone()), &d).is_ok());
    assert!(disk::verify_identity(&r, &Topology::new(), &d).is_err());
    let mut changed = d.clone();
    changed.serial = "replacement".into();
    assert!(disk::verify_identity(&r, &topology(changed), &d).is_err());
}
#[test]
fn no_stable_identity() {
    let mut d = disk();
    d.serial.clear();
    assert!(disk::identity(&Mock::new(vec![]), d).is_err());
}
#[test]
fn protect_whole_disk_and_members() {
    let d = disk();
    let mut t = topology(d.clone());
    let protected = BTreeSet::from([d.path.clone()]);
    assert!(disk::eligible(&t, &protected).is_empty());
    let mut md = d.clone();
    md.path = "/dev/md0".into();
    md.kernel = "md0".into();
    md.kind = "raid1".into();
    t.insert(md.path.clone(), node(md, &[&d.path], &[], ""));
    assert!(disk::eligible(&t, &protected).is_empty());
    let eligible = disk::eligible(&t, &BTreeSet::new());
    assert_eq!(eligible.len(), 1);
    assert_eq!(eligible[0].kind, "raid1");
}
#[test]
fn excludes_lvm_and_metadata() {
    for kind in ["lvm", "crypt", "raid", "container", "part"] {
        let mut d = disk();
        d.kind = kind.into();
        assert!(disk::eligible(&topology(d), &BTreeSet::new()).is_empty());
    }
}
#[test]
fn missing_and_wrong_files() {
    let f = Fixture::new();
    let image = f.image();
    assert!(image_catalog::checked_file(&image, &image.raw, image.raw_bytes).is_err());
    assert!(image.backup.is_none());
    std::fs::write(image.directory.join("small.img"), b"abc").unwrap();
    assert!(image_catalog::checked_file(&image, "small.img", 4).is_err());
    assert!(image_catalog::checked_file(&image, "small.img", 3).is_ok());
}
#[test]
fn invalid_gpt_and_checksum() {
    let f = Fixture::new();
    let image = f.image();
    assert!(gpt(
        &Mock::new(vec![out("invalid GPT")]),
        Path::new("test.img"),
        &image
    )
    .is_err());
    assert!(checksum(
        &Mock::new(vec![out(&format!("{}  file", "b".repeat(64)))]),
        Path::new("file"),
        Some(&"a".repeat(64))
    )
    .is_err());
    assert!(checksum(&Mock::new(vec![]), Path::new("file"), None).is_err());
}
#[test]
fn unexpected_partition_layout() {
    let f = Fixture::new();
    let image = f.image();
    let r = Mock::new(vec![out("No problems found"), out("1 2048 206847")]);
    assert!(gpt(&r, Path::new("test.img"), &image).is_err());
}
#[test]
fn command_failure_timeout_and_bad_json() {
    let r = Mock::new(vec![
        Ok(Output {
            stdout: String::new(),
            stderr: "denied".into(),
            code: Some(1),
        }),
        Err("timed out".into()),
    ]);
    assert!(checked(&r, "test", &[], 1).is_err());
    assert!(checked(&r, "test", &[], 1).is_err());
    assert!(disk::parse_topology("{broken").is_err());
}
#[test]
fn mandatory_statuses_block() {
    for status in [
        Status::Pending,
        Status::Running,
        Status::Warning,
        Status::Failed,
        Status::Skipped,
    ] {
        let mut r = passes_report();
        r.checks[0].status = status;
        assert!(!r.passed());
    }
    let mut r = passes_report();
    assert!(r.passed());
    r.complete = false;
    assert!(!r.passed());
}
#[test]
fn optional_checksum_skipped() {
    let mut r = passes_report();
    let mut c = r.checks[0].clone();
    c.id = "sha256".into();
    c.mandatory = false;
    c.status = Status::Skipped;
    r.checks.push(c);
    assert!(r.passed());
    r.checks.last_mut().unwrap().mandatory = true;
    assert!(!r.passed());
}
#[test]
fn cancelled_worker_drops_stale_results() {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut m = Manager {
        active: Some((rx, cancel.clone(), true)),
    };
    assert!(m.running());
    assert!(!m.start(Request {
        image_root: PathBuf::new(),
        image_directory: "Windows11IoTEnterpriseLTSC".into(),
        target: disk(),
        mode: Mode::Quick
    }));
    m.invalidate();
    assert!(cancel.load(Ordering::Relaxed));
    tx.send(Update::Finished(Box::new(passes_report())))
        .unwrap();
    assert!(m.poll().is_empty());
    assert!(!m.running());
}
#[test]
fn capacity_rules() {
    let f = Fixture::new();
    let image = f.image();
    let first = &image.partitions;
    assert!(partition_plan::plan(500061700096, 512, image.raw_bytes, first, &image.policy).is_ok());
    let mut smaller = image.policy.clone();
    smaller.profiles.last_mut().unwrap().allow_smaller = true;
    assert!(partition_plan::plan(256058064896, 512, image.raw_bytes, first, &smaller).is_ok());
    assert!(partition_plan::plan(1000000, 512, image.raw_bytes, first, &image.policy).is_err());
    let mut policy = image.policy.clone();
    policy.data_min_bytes = u64::MAX;
    assert!(partition_plan::plan(500061700096, 512, image.raw_bytes, first, &policy).is_err());
}

#[test]
fn read_only_and_sector_rules() {
    let d = disk();
    assert!(block_values(&d, d.bytes, "0", "512", 4096).is_ok());
    assert!(block_values(&d, d.bytes, "1", "512", 4096).is_err());
    assert!(block_values(&d, d.bytes, "0", "4096", 4096).is_err());
    assert!(block_values(&d, d.bytes - 512, "0", "512", 4096).is_err());
}

#[test]
fn mounted_partition_blocks() {
    let d = disk();
    let mut t = topology(d.clone());
    let mut part = d.clone();
    part.path = "/dev/testdisk1".into();
    part.kind = "part".into();
    part.major_minor = "8:1".into();
    t.insert(part.path.clone(), node(part, &[&d.path], &["/mnt"], "ext4"));
    let r = Mock::new(vec![out(r#"{"filesystems":[]}"#)]);
    assert!(disk::active_use_with(&r, &t, &d, |_| Ok(false)).is_err());
}
#[test]
fn active_swap_blocks() {
    let d = disk();
    let r = Mock::new(vec![
        out(r#"{"filesystems":[]}"#),
        out("/dev/testdisk partition 100 0"),
    ]);
    assert!(disk::active_use_with(&r, &topology(d.clone()), &d, |_| Ok(false)).is_err());
}
#[test]
fn holders_and_lvm_block() {
    let d = disk();
    let r = Mock::new(vec![out(r#"{"filesystems":[]}"#)]);
    assert!(disk::active_use_with(&r, &topology(d.clone()), &d, |_| Ok(true)).is_err());
    let mut t = topology(d.clone());
    let mut lvm = d.clone();
    lvm.path = "/dev/dm-0".into();
    lvm.kind = "lvm".into();
    t.insert(lvm.path.clone(), node(lvm, &[&d.path], &[], ""));
    assert!(disk::active_use_with(
        &Mock::new(vec![out(r#"{"filesystems":[]}"#)]),
        &t,
        &d,
        |_| Ok(false)
    )
    .is_err());
}
#[test]
fn findmnt_mounted_major_minor_blocks() {
    let d = disk();
    let r = Mock::new(vec![out(r#"{"filesystems":[{"maj:min":"8:0"}]}"#)]);
    assert!(disk::active_use_with(&r, &topology(d.clone()), &d, |_| Ok(false)).is_err());
}
#[test]
fn unknown_swap_file_blocks() {
    let d = disk();
    let r = Mock::new(vec![
        out(r#"{"filesystems":[]}"#),
        out("/swapfile file 100 0"),
    ]);
    assert!(disk::active_use_with(&r, &topology(d.clone()), &d, |_| Ok(false)).is_err());
}
#[test]
fn invalid_ntfsclone_blocks() {
    assert!(verify_ntfsclone(&Mock::new(vec![out("ERROR: corrupt backup")]), "backup").is_err());
    assert!(verify_ntfsclone(&Mock::new(vec![out("")]), "backup").is_err());
    assert!(verify_ntfsclone(&Mock::new(vec![out("image checked")]), "backup").is_ok());
}
#[test]
fn checksum_match_and_mismatch() {
    let hash = "a".repeat(64);
    assert!(checksum(
        &Mock::new(vec![out(&format!("{hash}  file"))]),
        Path::new("file"),
        Some(&hash)
    )
    .is_ok());
    assert!(checksum(
        &Mock::new(vec![out(&format!("{}  file", "b".repeat(64)))]),
        Path::new("file"),
        Some(&hash)
    )
    .is_err());
}
#[test]
fn blocked_controller_even_if_approved() {
    let f = Fixture::new();
    let mut i = f.image();
    i.approved_ids.push("8086:A77F".into());
    i.drivers.push("iaStorVD.sys".into());
    assert!(controller_policy("8086:A77F", "010400", &disk(), &i).is_err());
}
#[test]
fn unknown_raid_and_missing_driver_block() {
    let f = Fixture::new();
    let mut i = f.image();
    let mut d = disk();
    d.kind = "raid1".into();
    i.approved_ids.push("1234:5678".into());
    assert!(controller_policy("1234:5678", "010400", &d, &i).is_err());
}
#[test]
fn gpt_valid_and_changed_layout() {
    let f = Fixture::new();
    let image = f.image();
    let table = "1 2048\n2 206848\n3 239616\n4 56862720\n";
    let mut outputs = vec![out("No problems found"), out(table)];
    for (index, (p, g)) in image.partitions.iter().zip(&image.guids).enumerate() {
        outputs.push(out(&format!("Partition GUID code: {g}\nPartition unique GUID: 11111111-2222-3333-4444-55555555555{index}\nPartition name: '{}'\nFirst sector: {}\nLast sector: {}\nAttribute flags: 0000000000000000\n",p.name,p.start,p.end)));
    }
    assert_eq!(
        gpt(&Mock::new(outputs), Path::new("image"), &image)
            .unwrap()
            .len(),
        4
    );
    let r = Mock::new(vec![
        out("No problems found"),
        out(table),
        out("Partition GUID code: wrong\nFirst sector: 1\nLast sector: 2\nAttribute flags: 0"),
    ]);
    assert!(gpt(&r, Path::new("image"), &image).is_err());
}
#[test]
fn no_optional_failure_can_pass() {
    let mut r = passes_report();
    let mut c = r.checks[0].clone();
    c.mandatory = false;
    c.status = Status::Failed;
    r.checks.push(c);
    assert!(!r.passed());
}
#[test]
fn malformed_topology_and_empty_output_block() {
    for json in [
        "{}",
        r#"{"blockdevices":[]}"#,
        r#"{"blockdevices":[{"name":"/dev/sda"}]}"#,
    ] {
        assert!(disk::parse_topology(json).is_err());
    }
}
#[test]
fn policy_refuses_unapproved_shrink() {
    let f = Fixture::new();
    let image = f.image();
    let mut p = image.policy.clone();
    p.profiles.last_mut().unwrap().allow_smaller = false;
    p.data_min_bytes = 50 * 1073741824;
    assert!(
        partition_plan::plan(200000000000, 512, image.raw_bytes, &image.partitions, &p).is_err()
    );
}

#[test]
fn cancelled_validation_cannot_pass_or_write_report() {
    let f = Fixture::new();
    let cancel = AtomicBool::new(true);
    let r = run(
        Request {
            image_root: f.0.clone(),
            image_directory: "Windows11IoTEnterpriseLTSC".into(),
            target: disk(),
            mode: Mode::Quick,
        },
        &Mock::new(vec![]),
        &cancel,
        &|_| {},
    );
    assert!(!r.passed());
    assert!(!f.0.join("Backups").exists());
}

#[test]
fn capacity_profiles_and_exact_boundaries() {
    let f = Fixture::new();
    let i = f.image();
    for (bytes, profile, c) in [
        (64000000000, "64GB", 45u64),
        (128035676160, "128GB", 80),
        (256058064896, "256GB_PLUS", 150),
        (500061700096, "256GB_PLUS", 150),
        (1000204886016, "256GB_PLUS", 150),
        (2000000000000, "256GB_PLUS", 150),
        (60000000000, "64GB", 45),
        (100000000000, "128GB", 80),
        (200000000000, "256GB_PLUS", 150),
        (100000000000 - 512, "64GB", 45),
        (200000000000 - 512, "128GB", 80),
    ] {
        let p = partition_plan::plan(bytes, 512, i.raw_bytes, &i.partitions, &i.policy).unwrap();
        assert!(p.valid());
        assert_eq!(p.selected_profile, profile);
        assert_eq!(p.planned_windows_bytes, c * 1073741824);
    }
    assert!(partition_plan::plan(
        60000000000 - 512,
        512,
        i.raw_bytes,
        &i.partitions,
        &i.policy
    )
    .is_err());
    assert!(
        partition_plan::plan(60000000000 - 1, 512, i.raw_bytes, &i.partitions, &i.policy).is_err()
    );
    for (bytes, expected) in [
        (
            128035676160,
            [
                (2048, 206847),
                (206848, 239615),
                (239616, 168011775),
                (168011776, 248754175),
                (248754176, 250068991),
            ],
        ),
        (
            500061700096,
            [
                (2048, 206847),
                (206848, 239615),
                (239616, 314812415),
                (314812416, 975366143),
                (975366144, 976680959),
            ],
        ),
    ] {
        let p = partition_plan::plan(bytes, 512, i.raw_bytes, &i.partitions, &i.policy).unwrap();
        assert_eq!(
            p.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>(),
            expected
        );
        assert!(p.valid());
    }
}
#[test]
fn provisioning_modes_and_reduction() {
    use partition_plan::DataMode;
    let f = Fixture::new();
    let i = f.image();
    let mut policy = i.policy.clone();
    policy.data_mode = DataMode::RestoreBackup;
    policy.data_min_bytes = 94876205056;
    let p = partition_plan::plan(500061700096, 512, i.raw_bytes, &i.partitions, &policy).unwrap();
    assert_eq!(p.len(), 5);
    assert!(p.planned_data_bytes >= policy.data_min_bytes);
    assert!(partition_plan::plan(128035676160, 512, i.raw_bytes, &i.partitions, &policy).is_err());
    policy.data_mode = DataMode::CreateEmpty;
    policy.data_min_bytes = 50 * 1073741824;
    let p = partition_plan::plan(200000000000, 512, i.raw_bytes, &i.partitions, &policy).unwrap();
    assert!(p.preferred_reduced && p.valid());
    policy.profiles.last_mut().unwrap().allow_smaller = false;
    assert!(partition_plan::plan(200000000000, 512, i.raw_bytes, &i.partitions, &policy).is_err());
}
#[test]
fn invalid_policies_and_bounds() {
    let f = Fixture::new();
    let i = f.image();
    let mut policies = Vec::new();
    let mut p = i.policy.clone();
    p.profiles.clear();
    policies.push(p);
    let mut p = i.policy.clone();
    p.profiles[1].minimum_disk_bytes = p.profiles[0].minimum_disk_bytes;
    policies.push(p);
    let mut p = i.policy.clone();
    p.profiles[0].preferred_windows_bytes = 1;
    policies.push(p);
    let mut p = i.policy.clone();
    p.profiles[0].minimum_windows_bytes = 512;
    policies.push(p);
    let mut p = i.policy.clone();
    p.alignment_bytes = 1000;
    policies.push(p);
    for p in policies {
        assert!(partition_plan::validate_policy(&p, 512).is_err());
    }
    let mut parts = i.partitions.clone();
    parts[1].start = parts[0].end;
    assert!(partition_plan::plan(500061700096, 512, i.raw_bytes, &parts, &i.policy).is_err());
    let mut parts = i.partitions.clone();
    parts[3].end = u64::MAX;
    assert!(partition_plan::validate_bounds(&parts, i.raw_bytes / 512, 512).is_err());
    let mut p = i.policy.clone();
    p.data_min_bytes = u64::MAX;
    assert!(partition_plan::plan(500061700096, 512, i.raw_bytes, &i.partitions, &p).is_err());
}
fn replace_manifest(f: &Fixture, text: &str) -> Result<Image, String> {
    std::fs::write(
        f.0.join("OSImages/Windows11IoTEnterpriseLTSC/manifest.json"),
        text,
    )
    .unwrap();
    image_catalog::load(&f.0)
}
#[test]
fn manifest_versions_modes_and_strictness() {
    let f = Fixture::new();
    let v1 = include_str!("../../examples/Windows11IoTEnterpriseLTSC/manifest.v1.json");
    let restore =
        include_str!("../../examples/Windows11IoTEnterpriseLTSC/manifest.restore-backup.json");
    let create = include_str!("../../examples/Windows11IoTEnterpriseLTSC/manifest.json");
    assert_eq!(
        replace_manifest(&f, v1).unwrap().policy.data_mode,
        partition_plan::DataMode::RestoreBackup
    );
    assert!(replace_manifest(&f, restore).unwrap().backup.is_some());
    assert!(replace_manifest(&f, &create.replace("CREATE_EMPTY", "NONE")).is_err());
    assert!(replace_manifest(&f, create).unwrap().backup.is_none());
    assert!(replace_manifest(&f, &create.replace("CREATE_EMPTY", "UNKNOWN")).is_err());
    assert!(replace_manifest(
        &f,
        &create.replace("\"schema_version\": 2", "\"schema_version\": 3")
    )
    .is_err());
    let mut missing = restore.to_string();
    let pos = missing.rfind("\"data_backup\"").unwrap();
    missing.replace_range(pos..missing.len() - 1, "\"data_backup\": null\n");
    assert!(replace_manifest(&f, &missing).is_err());
    assert!(replace_manifest(&f, &create.replace("1048576", "1000")).is_err());
    assert!(replace_manifest(&f, &create.replace("\"NTFS\"", "\"FAT32\"")).is_err());
}
#[test]
fn mode_aware_progression_and_invalid_plans() {
    use partition_plan::DataMode;
    let f = Fixture::new();
    let i = f.image();
    let mut r = passes_report();
    assert!(r.passed());
    r.mode = Mode::Full;
    assert!(!r.passed());
    let mut c = r.checks[0].clone();
    c.id = "sha-raw".into();
    r.checks.push(c);
    assert!(r.passed());
    r.checks.push(r.checks[0].clone());
    assert!(!r.passed());
    r.checks.pop();
    r.plan.as_mut().unwrap().partitions[0].end = u64::MAX;
    assert!(!r.passed());
    let mut r = passes_report();
    let mut policy = i.policy.clone();
    policy.data_mode = DataMode::RestoreBackup;
    policy.data_min_bytes = 94876205056;
    r.plan = Some(
        partition_plan::plan(r.target.bytes, 512, i.raw_bytes, &i.partitions, &policy).unwrap(),
    );
    r.data_mode = Some(DataMode::RestoreBackup);
    r.mode = Mode::Full;
    let mut c = r.checks[0].clone();
    c.id = "sha-raw".into();
    r.checks.push(c);
    assert!(!r.passed());
    for c in &mut r.checks {
        if matches!(c.id.as_str(), "backup-file" | "ntfsclone" | "sha-data") {
            c.mandatory = true;
            c.status = Status::Passed;
            c.reason.clear();
        }
    }
    assert!(r.passed());
    r.checks.retain(|c| c.id != "protection");
    assert!(!r.passed());
}
#[test]
fn backup_file_validation_and_report_json() {
    let f = Fixture::new();
    let restore =
        include_str!("../../examples/Windows11IoTEnterpriseLTSC/manifest.restore-backup.json");
    let i = replace_manifest(&f, restore).unwrap();
    let b = i.backup.as_ref().unwrap();
    assert!(image_catalog::checked_file(&i, &b.filename, b.bytes).is_err());
    std::fs::write(i.directory.join(&b.filename), b"bad").unwrap();
    assert!(image_catalog::checked_file(&i, &b.filename, b.bytes).is_err());
    let report = passes_report();
    let v = json::parse(&report.json()).unwrap();
    assert_eq!(
        v.get("planning").get("selected_profile").str(),
        Some("256GB_PLUS")
    );
}

#[test]
fn mandatory_layout_and_obsolete_plan_rejection() {
    use partition_plan::{DataMode, Role};
    let f = Fixture::new();
    let mut i = f.image();
    i.partitions[3].unique_guid = Some("11111111-2222-3333-4444-555555555555".into());
    for mode in [DataMode::CreateEmpty, DataMode::RestoreBackup] {
        i.policy.data_mode = mode;
        if mode == DataMode::RestoreBackup {
            i.policy.data_min_bytes = 94876205056;
        }
        let p =
            partition_plan::plan(500061700096, 512, i.raw_bytes, &i.partitions, &i.policy).unwrap();
        assert!(p.valid());
        assert_eq!(p.len(), 5);
        let w = p.partition(Role::Windows).unwrap();
        let d = p.partition(Role::Data).unwrap();
        let r = p.partition(Role::Recovery).unwrap();
        assert_eq!(d.number, 4);
        assert_eq!(r.number, 5);
        assert_eq!(w.end + 1, d.start);
        assert_eq!(d.end + 1, r.start);
        assert_eq!(r.unique_guid, i.partitions[3].unique_guid);
        assert_eq!(r.size_bytes, 673185792);
        assert_eq!(r.end, 976680959);
        assert_eq!(
            d.operation,
            if mode == DataMode::CreateEmpty {
                "Create empty Data"
            } else {
                "Restore Data backup"
            }
        );
        let mut old = p.clone();
        old.partitions.swap(3, 4);
        assert!(!old.valid());
        let mut old = p.clone();
        old.planner_version = 1;
        assert!(!old.valid());
        let mut gap = p.clone();
        gap.partitions[3].start += 2048;
        assert!(!gap.valid());
    }
}

#[test]
fn flash_authorization_rejects_changed_inputs() {
    let mut approved = passes_report();
    approved.source_stamp = Some(crate::flash::test_stamp(1));
    assert!(approved.passed());
    assert!(crate::flash::authorize(true, &approved, &approved).is_ok());
    assert!(crate::flash::authorize(false, &approved, &approved).is_err());
    let mut fresh = approved.clone();
    fresh.target.serial.push('x');
    assert!(crate::flash::authorize(true, &approved, &fresh).is_err());
    fresh = approved.clone();
    fresh.source_stamp = Some(crate::flash::test_stamp(2));
    assert!(crate::flash::authorize(true, &approved, &fresh).is_err());
    fresh = approved.clone();
    fresh.plan.as_mut().unwrap().planner_version += 1;
    assert!(crate::flash::authorize(true, &approved, &fresh).is_err());
    fresh = approved.clone();
    fresh.complete = false;
    assert!(crate::flash::authorize(true, &approved, &fresh).is_err());
}
