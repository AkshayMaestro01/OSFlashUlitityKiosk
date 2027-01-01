use crate::{
    command_runner::{checked, Output, Runner},
    disk::{self, Disk},
    image_catalog::{self, Image},
    json,
    partition_plan::{DataMode, PartitionPlan},
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Pending,
    Running,
    Passed,
    Warning,
    Failed,
    Skipped,
}
impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Passed => "Passed",
            Self::Warning => "Warning",
            Self::Failed => "Failed",
            Self::Skipped => "Skipped",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Check {
    pub id: String,
    pub title: String,
    pub category: String,
    pub mandatory: bool,
    pub status: Status,
    pub description: String,
    pub expected: String,
    pub actual: String,
    pub reason: String,
    pub millis: u128,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Quick,
    Full,
}
#[derive(Clone, Debug)]
pub struct Report {
    pub id: String,
    pub timestamp: u64,
    pub os: String,
    pub source: String,
    pub image_directory: String,
    pub target: Disk,
    pub mode: Mode,
    pub controller: String,
    pub raid: String,
    pub boot: String,
    pub checks: Vec<Check>,
    pub plan: Option<PartitionPlan>,
    pub source_stamp: Option<crate::flash::SourceStamp>,
    pub data_mode: Option<DataMode>,
    pub commands: Vec<String>,
    pub complete: bool,
}
impl Report {
    pub fn passed(&self) -> bool {
        const REQUIRED: &[&str] = &[
            "root",
            "arch",
            "uefi",
            "tools",
            "memory",
            "tmp",
            "manifest",
            "mount",
            "raw-file",
            "gpt",
            "identity",
            "protection",
            "block",
            "use",
            "signatures",
            "raid",
            "controller",
            "plan",
        ];
        let Some(mode) = self.data_mode else {
            return false;
        };
        let Some(plan) = self.plan.as_ref() else {
            return false;
        };
        let expected = 5;
        let mut ids = std::collections::BTreeSet::new();
        if !self.complete
            || plan.data_mode != mode
            || !plan.valid()
            || plan.len() != expected
            || plan.target_capacity_bytes != self.target.bytes
            || !self.checks.iter().all(|c| ids.insert(c.id.as_str()))
        {
            return false;
        }
        let passed = |id: &str| {
            self.checks
                .iter()
                .any(|c| c.id == id && c.mandatory && c.status == Status::Passed)
        };
        if !REQUIRED
            .iter()
            .filter(|id| **id != "signatures")
            .all(|id| passed(id))
        {
            return false;
        }
        if !self.checks.iter().any(|c| {
            c.id == "signatures"
                && (c.status == Status::Passed
                    || (!c.mandatory
                        && c.status == Status::Warning
                        && c.reason.starts_with("Data-loss warning:")))
        }) {
            return false;
        }
        if mode == DataMode::RestoreBackup
            && !["backup-file", "ntfsclone"].iter().all(|id| passed(id))
        {
            return false;
        }
        if self.mode == Mode::Full
            && (!passed("sha-raw") || (mode == DataMode::RestoreBackup && !passed("sha-data")))
        {
            return false;
        }
        self.checks.iter().all(|c| {
            if c.mandatory {
                return c.status == Status::Passed;
            }
            match c.status {
                Status::Passed => true,
                Status::Warning => {
                    matches!(c.id.as_str(), "future-tools" | "hardware-health")
                        || (c.id == "signatures" && c.reason.starts_with("Data-loss warning:"))
                }
                Status::Skipped => {
                    (c.id == "sha256" && self.mode == Mode::Quick)
                        || (mode == DataMode::CreateEmpty
                            && matches!(c.id.as_str(), "backup-file" | "ntfsclone" | "sha-data")
                            && c.reason == "Not required by selected Data provisioning mode")
                }
                _ => false,
            }
        }) && (mode == DataMode::RestoreBackup
            || ["backup-file", "ntfsclone", "sha-data"].iter().all(|id| {
                self.checks
                    .iter()
                    .any(|c| c.id == *id && !c.mandatory && c.status == Status::Skipped)
            }))
    }
    pub fn json(&self) -> String {
        let q = json::quote;
        let checks = self.checks.iter().map(|c| format!(
            r#"{{"id":{},"title":{},"category":{},"mandatory":{},"status":{},"description":{},"expected":{},"actual":{},"reason":{},"duration_ms":{}}}"#,
            q(&c.id),q(&c.title),q(&c.category),c.mandatory,q(c.status.name()),q(&c.description),q(&c.expected),q(&c.actual),q(&c.reason),c.millis)).collect::<Vec<_>>().join(",");
        let layout = self.plan.as_ref().map(|plan| plan.partitions.iter().map(|p| format!(
            r#"{{"number":{},"name":{},"start":{},"end":{},"size_bytes":{},"type_guid":{},"unique_guid":{},"attributes":{},"filesystem":{},"operation":{}}}"#,
            p.number,q(&p.name),p.start,p.end,p.size_bytes,q(&p.type_guid),p.unique_guid.as_deref().map_or("null".into(),q),
            p.attributes.map_or("null".into(), |a| q(&format!("{a:016X}"))),q(&p.filesystem),q(&p.operation)
        )).collect::<Vec<_>>().join(",")).unwrap_or_default();
        let planning = self.plan.as_ref().map_or("null".into(), |p| format!(
            r#"{{"planner_version":{},"layout_policy":{},"schema_version":{},"selected_profile":{},"data_mode":{},"data_label":{},"intended_data_drive_letter":{},"target_capacity_bytes":{},"logical_sector_size":{},"alignment_bytes":{},"preferred_windows_bytes":{},"minimum_windows_bytes":{},"planned_windows_bytes":{},"planned_data_bytes":{},"minimum_data_bytes":{},"preferred_reduced":{},"reason":{},"partitions":[{}]}}"#,
            p.planner_version,q(&p.layout_policy),p.schema_version,q(&p.selected_profile),q(p.data_mode.name()),p.data_label.as_deref().map_or("null".into(),q),
            q("D"),p.target_capacity_bytes,p.logical_sector_size,
            p.alignment_bytes,p.preferred_windows_bytes,p.minimum_windows_bytes,p.planned_windows_bytes,
            p.planned_data_bytes,p.minimum_data_bytes,p.preferred_reduced,q(&p.reason),layout));
        let commands = self
            .commands
            .iter()
            .map(|s| q(s))
            .collect::<Vec<_>>()
            .join(",");
        let d = &self.target;
        format!(
            r#"{{"run_id":{},"timestamp_unix":{},"os":{},"source":{},"target":{{"path":{},"kernel":{},"major_minor":{},"model":{},"serial":{},"wwn":{},"bytes":{},"type":{},"transport":{},"logical_sector":{},"physical_sector":{},"readonly":{},"raid_uuid":{}}},"mode":{},"controller":{},"raid":{},"boot":{},"checks":[{}],"layout":[{}],"planning":{},"commands":[{}],"complete":{},"passed":{}}}"#,
            q(&self.id),
            self.timestamp,
            q(&self.os),
            q(&self.source),
            q(&d.path),
            q(&d.kernel),
            q(&d.major_minor),
            q(&d.model),
            q(&d.serial),
            q(&d.wwn),
            d.bytes,
            q(&d.kind),
            q(&d.transport),
            d.logical,
            d.physical,
            d.readonly,
            q(&d.raid_uuid),
            q(if self.mode == Mode::Quick {
                "QUICK"
            } else {
                "FULL"
            }),
            q(&self.controller),
            q(&self.raid),
            q(&self.boot),
            checks,
            layout,
            planning,
            commands,
            self.complete,
            self.passed()
        )
    }
}

pub enum Update {
    Check(Check),
    Finished(Box<Report>),
    Aborted,
}
pub struct Request {
    pub image_root: std::path::PathBuf,
    pub image_directory: String,
    pub target: Disk,
    pub mode: Mode,
}

pub fn view(
    disk: Option<&Disk>,
    checks: &[Check],
    report: Option<&Report>,
    running: bool,
    mode: Mode,
    scroll: usize,
) -> crate::ui::ValidationView {
    let mut summary = vec![
        "Image: unavailable".into(),
        disk.map(|d| {
            format!(
                "Target: {} | {:.1} GiB | {}",
                d.path,
                d.bytes as f64 / 1073741824.0,
                d.model
            )
        })
        .unwrap_or_else(|| "Target: none".into()),
        disk.map(|d| {
            format!(
                "Serial: {} | Transport: {} | {}",
                if d.serial.is_empty() {
                    "unavailable"
                } else {
                    &d.serial
                },
                d.transport,
                d.kind
            )
        })
        .unwrap_or_default(),
    ];
    if let Some(plan) = report.and_then(|r| r.plan.as_ref()) {
        summary[0] = format!(
            "Profile: {} | Data: {}",
            plan.selected_profile,
            plan.data_mode.name()
        );
        summary[2] = format!(
            "C: {:.2} GiB | D: {:.2} GiB",
            plan.planned_windows_bytes as f64 / 1073741824.0,
            plan.planned_data_bytes as f64 / 1073741824.0
        );
    }
    let mut rows = Vec::new();
    if let Some(plan) = report.and_then(|r| r.plan.as_ref()).filter(|p| p.valid()) {
        rows.push(("EFI | MSR | Windows C | Data D | Recovery".into(), 0x45d69a));
        for p in &plan.partitions {
            rows.push((
                format!("{}: {:.2} GiB", p.name, p.size_bytes as f64 / 1073741824.0),
                0xa9bfd9,
            ));
        }
        if plan.preferred_reduced {
            rows.push((plan.reason.clone(), 0xffbf55));
        }
    }
    for c in checks {
        let color = match c.status {
            Status::Passed => 0x45d69a,
            Status::Failed => 0xff6878,
            Status::Warning => 0xffbf55,
            Status::Running => 0x16aaff,
            Status::Pending | Status::Skipped => 0xa9bfd9,
        };
        rows.push((format!("{}  {}", c.status.name(), c.title), color));
        if !c.reason.is_empty() {
            let chars = c.reason.chars().collect::<Vec<_>>();
            for chunk in chars.chunks(57) {
                rows.push((format!("  {}", chunk.iter().collect::<String>()), color));
            }
        }
    }
    if let Some(r) = report {
        rows.push((
            format!("Controller: {} | RAID: {}", r.controller, r.raid),
            0xa9bfd9,
        ));
    }
    let progress = if running {
        format!(
            "Validating... {} checks completed",
            checks
                .iter()
                .filter(|c| c.status != Status::Running)
                .count()
        )
    } else if let Some(r) = report {
        if r.passed() {
            "Validation completed successfully".into()
        } else {
            "Validation failed - review results".into()
        }
    } else {
        "Ready to validate".into()
    };
    let layout_preview = report
        .filter(|r| r.passed())
        .and_then(|r| r.plan.as_ref())
        .map(|p| {
            p.partitions
                .iter()
                .map(|part| {
                    format!(
                        "{}  {}  |  {:.2} GiB",
                        part.number,
                        part.name,
                        part.size_bytes as f64 / 1073741824.0
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    crate::ui::ValidationView {
        flash: None,
        summary,
        layout_preview,
        rows: rows.into_iter().skip(scroll).take(4).collect(),
        progress,
        running,
        passed: report.is_some_and(Report::passed),
        finished: report.is_some(),
        full: mode == Mode::Full,
    }
}

pub struct Manager {
    active: Option<(mpsc::Receiver<Update>, Arc<AtomicBool>, bool)>,
}
impl Manager {
    pub fn new() -> Self {
        Self { active: None }
    }
    pub fn running(&self) -> bool {
        self.active.is_some()
    }
    pub fn invalidate(&mut self) {
        if let Some((_, cancel, valid)) = self.active.as_mut() {
            *valid = false;
            cancel.store(true, Ordering::Relaxed);
        }
    }
    pub fn start(&mut self, request: Request) -> bool {
        if self.running() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| {
                let runner = crate::command_runner::SystemRunner {
                    cancelled: worker_cancel.clone(),
                };
                run(request, &runner, &worker_cancel, &|u| {
                    let _ = tx.send(u);
                })
            });
            let _ = tx.send(match result {
                Ok(r) => Update::Finished(Box::new(r)),
                Err(_) => Update::Aborted,
            });
        });
        self.active = Some((rx, cancel, true));
        true
    }
    pub fn poll(&mut self) -> Vec<Update> {
        let mut updates = Vec::new();
        let mut done = false;
        if let Some((rx, _, valid)) = self.active.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(u) => {
                        let terminal = matches!(u, Update::Finished(_) | Update::Aborted);
                        if *valid {
                            updates.push(u);
                        }
                        if terminal {
                            done = true;
                            break;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if *valid {
                            updates.push(Update::Aborted);
                        }
                        done = true;
                        break;
                    }
                }
            }
        }
        if done {
            self.active = None;
        }
        updates
    }
}

struct Recording<'a> {
    inner: &'a dyn Runner,
    commands: Mutex<Vec<String>>,
}
impl Runner for Recording<'_> {
    fn run(&self, p: &str, a: &[String], t: Duration) -> Result<Output, String> {
        self.commands.lock().expect("command log").push(format!(
            "{p} {}",
            a.iter()
                .map(|s| json::quote(s))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        self.inner.run(p, a, t)
    }
}
struct Session<'a> {
    report: Report,
    tx: &'a dyn Fn(Update),
    cancel: &'a AtomicBool,
}
impl Session<'_> {
    fn check(
        &mut self,
        id: &str,
        title: &str,
        category: &str,
        mandatory: bool,
        expected: &str,
        f: impl FnOnce() -> Result<String, String>,
    ) {
        let start = Instant::now();
        let mut c = Check {
            id: id.into(),
            title: title.into(),
            category: category.into(),
            mandatory,
            status: Status::Pending,
            description: title.into(),
            expected: expected.into(),
            actual: String::new(),
            reason: String::new(),
            millis: 0,
        };
        c.status = Status::Running;
        (self.tx)(Update::Check(c.clone()));
        let result = if self.cancel.load(Ordering::Relaxed) {
            Err("validation cancelled".into())
        } else {
            f()
        };
        match result {
            Ok(actual) => {
                c.status = Status::Passed;
                c.actual = actual;
            }
            Err(reason) => {
                c.status = if mandatory {
                    Status::Failed
                } else {
                    Status::Warning
                };
                c.reason = reason;
            }
        }
        c.millis = start.elapsed().as_millis();
        (self.tx)(Update::Check(c.clone()));
        self.report.checks.push(c);
    }
    fn skipped(&mut self, id: &str, title: &str, reason: &str) {
        let c = Check {
            id: id.into(),
            title: title.into(),
            category: "Integrity".into(),
            mandatory: false,
            status: Status::Skipped,
            description: title.into(),
            expected: String::new(),
            actual: String::new(),
            reason: reason.into(),
            millis: 0,
        };
        (self.tx)(Update::Check(c.clone()));
        self.report.checks.push(c);
    }
}

fn output_contains(s: &str, forbidden: &[&str]) -> bool {
    let s = s.to_ascii_lowercase();
    forbidden.iter().any(|word| s.contains(word))
}

fn gpt(r: &dyn Runner, path: &Path, image: &Image) -> Result<Vec<(u64, String, String)>, String> {
    let path = path.to_str().ok_or("non-UTF8 image path")?;
    let verify = checked(r, "sgdisk", &["--verify", path], 60)?;
    if !verify.contains("No problems found")
        || output_contains(&verify, &["error", "invalid", "corrupt", "warning"])
    {
        return Err(format!("GPT verification: {}", verify.trim()));
    }
    let table = checked(r, "sgdisk", &["--print", path], 60)?;
    if output_contains(&table, &["invalid", "corrupt", "error", "warning"]) {
        return Err(table);
    }
    // The print output must contain exactly the expected partition rows.
    let rows = table
        .lines()
        .filter(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|s| s.parse::<u32>().is_ok())
        })
        .count();
    if rows != image.partitions.len() {
        return Err(format!(
            "expected {} partitions, found {rows}",
            image.partitions.len()
        ));
    }
    let mut attributes = Vec::new();
    for (i, p) in image.partitions.iter().enumerate() {
        let n = (i + 1).to_string();
        let info = checked(r, "sgdisk", &["--info", &n, path], 60)?;
        let number = |label: &str| {
            info.lines()
                .find_map(|l| l.strip_prefix(label))
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse::<u64>().ok())
        };
        let guid = info
            .lines()
            .find_map(|l| l.strip_prefix("Partition GUID code:"))
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or("");
        let flags = info
            .lines()
            .find_map(|l| l.strip_prefix("Attribute flags:"))
            .and_then(|s| u64::from_str_radix(s.trim(), 16).ok())
            .ok_or("missing GPT attributes")?;
        if number("First sector:") != Some(p.start)
            || number("Last sector:") != Some(p.end)
            || !guid.eq_ignore_ascii_case(&image.guids[i])
            || p.attributes.is_some_and(|a| a != flags)
        {
            return Err(format!(
                "partition {n} differs from manifest: {}",
                info.trim()
            ));
        }
        let unique = info
            .lines()
            .find_map(|l| l.strip_prefix("Partition unique GUID:"))
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| crate::partition_plan::valid_guid(s))
            .ok_or("missing or invalid partition unique GUID")?;
        if p.unique_guid.as_ref().is_some_and(|g| g != &unique) {
            return Err("partition unique GUID mismatch".into());
        }
        let name = info
            .lines()
            .find_map(|l| l.strip_prefix("Partition name:"))
            .map(str::trim)
            .and_then(|s| {
                s.strip_prefix(char::from(39))
                    .and_then(|s| s.strip_suffix(char::from(39)))
            })
            .ok_or("missing GPT partition name")?
            .to_owned();
        attributes.push((flags, unique, name));
    }
    Ok(attributes)
}

fn checksum(r: &dyn Runner, path: &Path, expected: Option<&str>) -> Result<String, String> {
    let expected = expected.ok_or("trusted SHA-256 missing from manifest")?;
    let path = path.to_str().ok_or("non-UTF8 path")?;
    let output = checked(r, "sha256sum", &["--", path], 7200)?;
    let hash = output
        .split_whitespace()
        .next()
        .ok_or("empty checksum output")?;
    if hash.len() != 64 || !hash.eq_ignore_ascii_case(expected) {
        return Err("SHA-256 mismatch".into());
    }
    Ok(hash.into())
}

fn verify_ntfsclone(r: &dyn Runner, path: &str) -> Result<String, String> {
    let args = vec!["--restore-image".into(), "--no-action".into(), path.into()];
    let result = r.run("ntfsclone", &args, Duration::from_secs(7200))?;
    let out = format!("{}\n{}", result.stdout, result.stderr);
    if result.code != Some(0) || output_contains(&out, &["error", "corrupt", "failed"]) {
        return Err(out);
    }
    if out.trim().is_empty() {
        return Err("empty NTFSCLONE verification output".into());
    }
    Ok("backup verified without writing".into())
}

fn block_values(d: &Disk, size: u64, ro: &str, ss: &str, ps: u64) -> Result<String, String> {
    if size != d.bytes
        || ro.trim() != "0"
        || ss.trim() != "512"
        || ps != d.physical
        || d.readonly
        || d.logical != 512
    {
        return Err(format!(
            "size={size}, ro={}, logical={}, physical={ps}",
            ro.trim(),
            ss.trim()
        ));
    }
    Ok(format!("{size} bytes, 512/{ps} sectors"))
}

fn read_sys(path: impl AsRef<Path>) -> Result<String, String> {
    std::fs::read_to_string(path.as_ref())
        .map(|s| s.trim().into())
        .map_err(|e| format!("{}: {e}", path.as_ref().display()))
}

// Inspect only PCI ancestors of the selected device and its physical backing devices.
pub(crate) fn controller(
    nodes: &disk::Topology,
    target: &Disk,
    image: &Image,
) -> Result<String, String> {
    let ancestors = disk::ancestors(nodes, &target.path)?;
    let mut controllers = Vec::new();
    for path in ancestors {
        let n = &nodes[&path];
        if n.disk.kind != "disk" {
            continue;
        }
        let sys = std::fs::canonicalize(format!("/sys/class/block/{}/device", n.disk.kernel))
            .map_err(|e| format!("device ancestry: {e}"))?;
        let mut found = false;
        for dir in sys.ancestors() {
            let (Ok(v), Ok(d), Ok(class)) = (
                read_sys(dir.join("vendor")),
                read_sys(dir.join("device")),
                read_sys(dir.join("class")),
            ) else {
                continue;
            };
            let id = format!(
                "{}:{}",
                v.trim_start_matches("0x"),
                d.trim_start_matches("0x")
            )
            .to_ascii_uppercase();
            if image
                .blocked_ids
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&id))
            {
                return Err(format!(
                    "unsupported PCI controller {id} on target ancestry"
                ));
            }
            let class = class.trim_start_matches("0x");
            if class.starts_with("0106") || class.starts_with("0108") || class.starts_with("0104") {
                controllers.push((id, class.to_owned()));
                found = true;
            }
        }
        if !found {
            return Err(format!(
                "cannot identify storage controller for {}",
                n.disk.path
            ));
        }
    }
    if controllers.is_empty() {
        return Err("no physical storage controller identified".into());
    }
    for (id, class) in &controllers {
        controller_policy(id, class, target, image)?;
    }
    Ok(controllers
        .iter()
        .map(|(id, class)| format!("{id} ({class})"))
        .collect::<Vec<_>>()
        .join(", "))
}

fn controller_policy(id: &str, class: &str, target: &Disk, image: &Image) -> Result<(), String> {
    if image.blocked_ids.iter().any(|x| x.eq_ignore_ascii_case(id)) {
        return Err(format!("unsupported PCI controller {id}"));
    }
    let approved = image
        .approved_ids
        .iter()
        .any(|x| x.eq_ignore_ascii_case(id));
    if approved {
        let drivers = image
            .controller_drivers
            .get(&id.to_ascii_uppercase())
            .ok_or_else(|| format!("controller {id} has no declared driver mapping"))?;
        if drivers.is_empty()
            || !drivers
                .iter()
                .all(|d| image.drivers.iter().any(|x| x.eq_ignore_ascii_case(d)))
        {
            return Err(format!(
                "controller {id} lacks declared boot-critical drivers"
            ));
        }
    }
    let kind = if target.kind == "raid1" {
        "md_raid1"
    } else if class.starts_with("0108") {
        "nvme"
    } else if class.starts_with("0104") || target.model.to_ascii_lowercase().contains("raid") {
        "hardware_raid"
    } else {
        "sata"
    };
    if !image.supported.iter().any(|s| s == kind) {
        return Err(format!("{kind} unsupported by image"));
    }
    let sata_logical_raid = kind == "hardware_raid"
        && class.starts_with("0106")
        && target.model.to_ascii_lowercase().contains("h/w raid1");
    if !approved
        && (kind == "sata" || sata_logical_raid)
        && !image
            .drivers
            .iter()
            .any(|d| d.eq_ignore_ascii_case("storahci.sys"))
    {
        return Err("AHCI boot driver is not declared in the image profile".into());
    }
    if kind != "sata" && !sata_logical_raid && !approved {
        return Err(format!(
            "controller {id} for {kind} lacks explicit image approval"
        ));
    }
    if id.starts_with("8086:") && class.starts_with("0104") && !approved {
        return Err(format!(
            "Intel RST controller {id} lacks a verified boot driver"
        ));
    }
    Ok(())
}

pub(crate) fn raid(r: &dyn Runner, d: &Disk) -> Result<String, String> {
    if d.kind != "raid1" {
        return Ok("No assembled MD array selected".into());
    }
    let base = format!("/sys/class/block/{}/md", d.kernel);
    let level = read_sys(format!("{base}/level"))?;
    let degraded = read_sys(format!("{base}/degraded"))?;
    let sync = read_sys(format!("{base}/sync_action"))?;
    let state = read_sys(format!("{base}/array_state"))?;
    let expected = read_sys(format!("{base}/raid_disks"))?;
    let detail = checked(r, "mdadm", &["--detail", "--export", &d.path], 30)?;
    let members = detail
        .lines()
        .filter(|l| l.starts_with("MD_DEVICE_") && l.contains("_DEV="))
        .count();
    raid_state(&level, &degraded, &sync, &state, &expected, members)?;
    Ok(format!("{level}, {members} members, {state}, idle"))
}

fn raid_state(
    level: &str,
    degraded: &str,
    sync: &str,
    state: &str,
    expected: &str,
    members: usize,
) -> Result<(), String> {
    if level != "raid1"
        || degraded != "0"
        || sync != "idle"
        || !matches!(state, "clean" | "active" | "read-auto")
        || expected != "2"
        || members != 2
    {
        return Err(format!("level={level}, degraded={degraded}, sync={sync}, state={state}, expected={expected}, members={members}"));
    }
    Ok(())
}

fn available(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let p = dir.join(name);
        let Ok(meta) = p.metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            meta.is_file()
        }
    })
}

pub fn discover() -> Result<Vec<Disk>, String> {
    let r = crate::command_runner::SystemRunner {
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    let configured = image_catalog::data_dir();
    let root = configured.canonicalize().map_err(|e| {
        format!(
            "DATA path {} unavailable: {e}. Check OSFLASH_DATA_DIR and mount DATA.",
            configured.display()
        )
    })?;
    let root_str = root.to_str().ok_or("DATA path is not UTF-8")?;
    let mount = checked(
        &r,
        "findmnt",
        &[
            "--json",
            "--mountpoint",
            root_str,
            "--output",
            "TARGET,MAJ:MIN",
        ],
        30,
    )
    .map_err(|e| format!("DATA is not mounted at {root_str}; check OSFLASH_DATA_DIR ({e})"))?;
    let mount = json::parse(&mount)?;
    if !mount.get("filesystems").array().is_some_and(|a| {
        a.iter()
            .any(|v| v.get("target").str() == Some(root_str) && v.get("maj:min").str().is_some())
    }) {
        return Err(format!("Cannot verify DATA mount at {root_str}"));
    }
    let nodes = disk::topology(&r)?;
    // Protect DATA and any nested mounts before offering disks. Image files
    // need not be present yet; their integrity is checked in Step 3.
    let mounts = json::parse(&checked(
        &r,
        "findmnt",
        &["--json", "--output", "TARGET"],
        30,
    )?)?;
    fn nested(v: &json::Value, root: &Path, paths: &mut Vec<std::path::PathBuf>) {
        if let Some(s) = v.get("target").str() {
            let p = Path::new(s);
            if p != root && p.starts_with(root) {
                paths.push(p.to_owned());
            }
        }
        if let Some(children) = v.get("children").array() {
            for child in children {
                nested(child, root, paths);
            }
        }
    }
    let mut paths = vec![Path::new("/").to_owned(), root.clone()];
    for v in mounts
        .get("filesystems")
        .array()
        .ok_or("missing findmnt filesystems")?
    {
        nested(v, &root, &mut paths);
    }
    let refs = paths.iter().map(|p| p.as_path()).collect::<Vec<_>>();
    let protected = disk::protected(&r, &nodes, &refs)?;
    let mut result = Vec::new();
    let mut rejected = Vec::new();
    for d in disk::eligible(&nodes, &protected) {
        match disk::identity(&r, d.clone()) {
            Ok(d) => result.push(d),
            Err(e) => rejected.push(format!("{}: {e}", d.path)),
        }
    }
    if result.is_empty() {
        return Err(if rejected.is_empty() {
            format!(
                "No eligible disks. Boot/DATA disks are protected. Protected: {}",
                protected.into_iter().collect::<Vec<_>>().join(", ")
            )
        } else {
            rejected.join("; ")
        });
    }
    Ok(result)
}

pub fn run(
    request: Request,
    runner: &dyn Runner,
    cancel: &AtomicBool,
    tx: &dyn Fn(Update),
) -> Report {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let recorder = Recording {
        inner: runner,
        commands: Mutex::new(Vec::new()),
    };
    let r: &dyn Runner = &recorder;
    let mut s = Session {
        report: Report {
            id: format!(
                "{}-{}-{}",
                now.as_secs(),
                std::process::id(),
                now.subsec_nanos()
            ),
            timestamp: now.as_secs(),
            os: String::new(),
            source: String::new(),
            image_directory: request.image_directory.clone(),
            target: request.target.clone(),
            mode: request.mode,
            controller: String::new(),
            raid: String::new(),
            boot: String::new(),
            checks: Vec::new(),
            plan: None,
            source_stamp: None,
            data_mode: None,
            commands: Vec::new(),
            complete: false,
        },
        tx,
        cancel,
    };
    s.check(
        "root",
        "Root privileges",
        "Environment",
        true,
        "uid 0",
        || {
            let uid = checked(r, "id", &["-u"], 10)?;
            if uid.trim() != "0" {
                return Err(format!("uid {}", uid.trim()));
            }
            Ok("root".into())
        },
    );
    s.check(
        "arch",
        "CPU architecture",
        "Environment",
        true,
        "x86_64",
        || {
            let arch = checked(r, "uname", &["-m"], 10)?;
            if arch.trim() != "x86_64" {
                return Err(arch);
            }
            Ok(arch.trim().into())
        },
    );
    s.check(
        "uefi",
        "UEFI boot mode",
        "Environment",
        true,
        "UEFI",
        || {
            if !Path::new("/sys/firmware/efi").is_dir() {
                return Err("Legacy BIOS or UEFI unavailable".into());
            }
            Ok("UEFI".into())
        },
    );
    s.report.boot = "UEFI required".into();
    let image = if request.image_directory == "Windows11IoTEnterpriseLTSC" {
        image_catalog::load(&request.image_root)
    } else {
        image_catalog::load_named(&request.image_root, &request.image_directory)
    };
    s.check(
        "tools",
        "Required utilities",
        "Environment",
        true,
        "validation tools installed",
        || {
            let required = [
                "lsblk", "findmnt", "blockdev", "sgdisk", "swapon", "wipefs", "id", "uname",
                "free", "df",
            ];
            let mut required = required.to_vec();
            if image
                .as_ref()
                .is_ok_and(|i| i.policy.data_mode == DataMode::RestoreBackup)
            {
                required.push("ntfsclone");
            }
            let missing = required
                .iter()
                .filter(|n| !available(n))
                .copied()
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                return Err(format!("missing {}", missing.join(", ")));
            }
            Ok(required.join(", "))
        },
    );
    s.check(
        "future-tools",
        "Future workflow utilities",
        "Environment",
        false,
        "optional tools available",
        || {
            let mut future = vec![
                "blkid",
                "dd",
                "ntfsresize",
                "ntfsinfo",
                "cmp",
                "mdadm",
                "efibootmgr",
                "partprobe",
                "sha256sum",
                "lspci",
            ];
            if image
                .as_ref()
                .is_ok_and(|i| i.policy.data_mode == DataMode::CreateEmpty)
            {
                future.push("mkfs.ntfs");
            }
            let missing = future
                .into_iter()
                .filter(|n| !available(n))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                return Err(format!(
                    "conditional/future tools missing: {}",
                    missing.join(", ")
                ));
            }
            Ok("available".into())
        },
    );
    s.check(
        "memory",
        "Available memory",
        "Environment",
        true,
        "at least 256 MiB available",
        || {
            let out = checked(r, "free", &["-b"], 10)?;
            let n = out
                .lines()
                .find_map(|l| l.strip_prefix("Mem:"))
                .and_then(|l| l.split_whitespace().last())
                .and_then(|n| n.parse::<u64>().ok())
                .ok_or("invalid free output")?;
            if n < 268435456 {
                return Err(format!("only {n} bytes available"));
            }
            Ok(format!("{n} bytes"))
        },
    );
    s.check(
        "tmp",
        "Temporary storage",
        "Environment",
        true,
        "778043392 bytes plus 256 MiB overhead",
        || {
            let out = checked(r, "df", &["-B1", "--output=avail", "/tmp"], 10)?;
            let n = out
                .lines()
                .last()
                .and_then(|l| l.trim().parse::<u64>().ok())
                .ok_or("invalid df output")?;
            if n < 1046478848 {
                return Err(format!("only {n} bytes available"));
            }
            Ok(format!("{n} bytes"))
        },
    );
    s.check(
        "manifest",
        "Image manifest",
        "Source",
        true,
        "valid supported manifest",
        || image.as_ref().map(|i| i.os.clone()).map_err(Clone::clone),
    );
    let mut safe_report_root = None;
    if let Ok(mut image) = image {
        s.report.data_mode = Some(image.policy.data_mode);
        s.report.source_stamp = crate::flash::SourceStamp::capture(&image).ok();
        s.report.os = image.os.clone();
        s.report.source = format!(
            "{} | {} {} | required drivers: {}",
            image.directory.display(),
            image.arch,
            image.table,
            image.drivers.join(", ")
        );
        s.report.boot = image.boot.clone();
        let mut mounted = false;
        s.check(
            "mount",
            "DATA mount",
            "Source",
            true,
            "configured DATA is a mount point",
            || {
                let root = image.root.to_str().ok_or("invalid DATA path")?;
                let out = checked(
                    r,
                    "findmnt",
                    &[
                        "--json",
                        "--mountpoint",
                        root,
                        "--output",
                        "SOURCE,TARGET,MAJ:MIN,FSTYPE,OPTIONS",
                    ],
                    30,
                )?;
                let v = json::parse(&out)?;
                let fs = v
                    .get("filesystems")
                    .array()
                    .and_then(|a| a.first())
                    .ok_or("DATA is not mounted")?;
                if fs.get("target").str() != Some(root) || fs.get("maj:min").str().is_none() {
                    return Err("DATA mount identity unavailable".into());
                }
                mounted = true;
                Ok(fs.get("source").str().unwrap_or("").into())
            },
        );
        let raw = image_catalog::checked_file(&image, &image.raw, image.raw_bytes);
        let backup = image
            .backup
            .as_ref()
            .map(|b| image_catalog::checked_file(&image, &b.filename, b.bytes));
        if let Some(win) = &image.windows_backup {
            s.check(
                "windows-clone",
                "Windows backup SHA-256",
                "Source",
                true,
                "verified Windows NTFSCLONE",
                || {
                    let path = image_catalog::checked_file(&image, &win.filename, win.bytes)?;
                    checksum(r, &path, win.sha.as_deref())
                },
            );
        }
        s.check(
            "raw-file",
            "RAW image size and readability",
            "Source",
            true,
            &image.raw_bytes.to_string(),
            || {
                raw.as_ref()
                    .map(|p| p.display().to_string())
                    .map_err(Clone::clone)
            },
        );
        if let Some(backup) = &backup {
            s.check(
                "backup-file",
                "NTFSCLONE size and readability",
                "Source",
                true,
                "recorded backup size",
                || {
                    backup
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .map_err(Clone::clone)
                },
            );
        } else {
            s.skipped(
                "backup-file",
                "NTFSCLONE size and readability",
                "Not required by selected Data provisioning mode",
            );
        }
        let mut source_attributes = None;
        s.check(
            "gpt",
            "Source GPT and partition layout",
            "Source",
            true,
            "manifest partition types and bounds",
            || {
                source_attributes = Some(gpt(r, raw.as_ref().map_err(Clone::clone)?, &image)?);
                Ok("GPT and partition types and boundaries match".into())
            },
        );
        if let Some(flags) = source_attributes {
            for (p, (flag, unique, name)) in image.partitions.iter_mut().zip(flags) {
                p.attributes = Some(flag);
                p.unique_guid = Some(unique);
                p.gpt_name = Some(name);
            }
        }
        if let Some(backup) = &backup {
            s.check(
                "ntfsclone",
                "NTFSCLONE integrity",
                "Source",
                true,
                "read-only no-action verification",
                || {
                    let p = backup
                        .as_ref()
                        .map_err(Clone::clone)?
                        .to_str()
                        .ok_or("invalid backup path")?;
                    verify_ntfsclone(r, p)
                },
            );
        } else {
            s.skipped(
                "ntfsclone",
                "NTFSCLONE integrity",
                "Not required by selected Data provisioning mode",
            );
        }
        if request.mode == Mode::Full {
            s.check(
                "sha-raw",
                "RAW SHA-256",
                "Integrity",
                true,
                "recorded checksum",
                || {
                    checksum(
                        r,
                        raw.as_ref().map_err(Clone::clone)?,
                        image.raw_sha.as_deref(),
                    )
                },
            );
        } else {
            s.skipped("sha256", "SHA-256 verification", "QUICK mode");
        }
        if let Some(backup) = &backup {
            if request.mode == Mode::Full {
                s.check(
                    "sha-data",
                    "Backup SHA-256",
                    "Integrity",
                    true,
                    "recorded checksum",
                    || {
                        checksum(
                            r,
                            backup.as_ref().map_err(Clone::clone)?,
                            image.backup.as_ref().and_then(|b| b.sha.as_deref()),
                        )
                    },
                );
            }
        } else {
            s.skipped(
                "sha-data",
                "Backup SHA-256",
                "Not required by selected Data provisioning mode",
            );
        }
        let nodes = disk::topology(r);
        let mut current = None;
        s.check(
            "identity",
            "Target identity",
            "Target",
            true,
            "same stable disk identity",
            || {
                let nodes = nodes.as_ref().map_err(Clone::clone)?;
                let d = disk::verify_identity(r, nodes, &request.target)?;
                current = Some(d.clone());
                Ok(d.path)
            },
        );
        let mut safe = false;
        s.check(
            "protection",
            "Protect boot and DATA disks",
            "Target",
            true,
            "target independent of boot and image storage",
            || {
                let nodes = nodes.as_ref().map_err(Clone::clone)?;
                let raw = raw.as_ref().map_err(Clone::clone)?;
                let mut refs = vec![Path::new("/"), image.root.as_path(), raw.as_path()];
                if let Some(backup) = &backup {
                    refs.push(backup.as_ref().map_err(Clone::clone)?.as_path());
                }
                let protected = disk::protected(r, nodes, &refs)?;
                if !disk::eligible(nodes, &protected)
                    .iter()
                    .any(|d| d.path == request.target.path)
                {
                    return Err("target is protected, a storage member, or unsupported".into());
                }
                if current.is_none() {
                    return Err("identity not verified".into());
                }
                safe = true;
                Ok("physical backing disks excluded".into())
            },
        );
        s.check(
            "block",
            "Block device and capacity",
            "Target",
            true,
            "matching capacity and writable 512-byte sectors",
            || {
                let d = current.as_ref().ok_or("target identity unavailable")?;
                let p = &d.path;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::FileTypeExt;
                    if !std::fs::metadata(p)
                        .map_err(|e| e.to_string())?
                        .file_type()
                        .is_block_device()
                    {
                        return Err("target is not a block device".into());
                    }
                }
                let size = checked(r, "blockdev", &["--getsize64", p], 30)?
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| "invalid capacity")?;
                let ro = checked(r, "blockdev", &["--getro", p], 30)?;
                let ss = checked(r, "blockdev", &["--getss", p], 30)?;
                let ps = checked(r, "blockdev", &["--getpbsz", p], 30)?
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| "invalid physical sector")?;
                block_values(d, size, &ro, &ss, ps)
            },
        );
        s.check(
            "use",
            "Mounted storage, swap and dependencies",
            "Target",
            true,
            "no active use",
            || {
                disk::active_use(
                    r,
                    nodes.as_ref().map_err(Clone::clone)?,
                    current.as_ref().ok_or("target identity unavailable")?,
                )?;
                Ok("no mounts, swap or holders".into())
            },
        );
        s.check(
            "signatures",
            "Existing disk signatures",
            "Target",
            true,
            "read-only inspection",
            || {
                let out = checked(
                    r,
                    "wipefs",
                    &["--no-act", "--json", &request.target.path],
                    30,
                )?;
                let v = json::parse(&out)?;
                let sig = v.get("signatures").array().ok_or("missing signatures")?;
                if !sig.is_empty() {
                    return Err(format!(
                        "Data-loss warning: {} existing signatures; target data would be lost",
                        sig.len()
                    ));
                }
                Ok("no signatures".into())
            },
        );
        // Existing signatures are informational, never a blocker.
        if let Some(c) = s.report.checks.last_mut() {
            if c.status == Status::Failed && c.reason.starts_with("Data-loss warning:") {
                c.status = Status::Warning;
                c.mandatory = false;
                (s.tx)(Update::Check(c.clone()));
            }
        }
        s.check(
            "raid",
            "RAID readiness",
            "Storage",
            true,
            "healthy idle writable RAID1 or normal disk",
            || raid(r, &request.target),
        );
        s.report.raid = s
            .report
            .checks
            .last()
            .map(|c| {
                if c.status == Status::Passed {
                    c.actual.clone()
                } else {
                    c.reason.clone()
                }
            })
            .unwrap_or_default();
        s.check(
            "controller",
            "Windows controller compatibility",
            "Storage",
            true,
            "approved target controller",
            || {
                let c = controller(
                    nodes.as_ref().map_err(Clone::clone)?,
                    &request.target,
                    &image,
                )?;
                Ok(c)
            },
        );
        s.report.controller = s
            .report
            .checks
            .last()
            .map(|c| c.actual.clone())
            .unwrap_or_default();
        if request.target.kind == "disk"
            && (request
                .target
                .model
                .to_ascii_lowercase()
                .contains("h/w raid")
                || s.report.controller.contains("(0104"))
        {
            s.check("hardware-health","Hardware RAID member health","Storage",false,"controller health visibility",||
                Err("Hardware RAID member health could not be verified through the logical disk".into()));
        }
        let mut plan = None;
        s.check(
            "plan",
            "Proposed partition layout",
            "Planning",
            true,
            "aligned non-overlapping GPT layout",
            || {
                let target = current.as_ref().ok_or("target identity unavailable")?;
                let result = crate::partition_plan::plan(
                    target.bytes,
                    image.sector,
                    image.raw_bytes,
                    &image.partitions,
                    &image.policy,
                )?;
                let description = result.reason.clone();
                plan = Some(result);
                Ok(description)
            },
        );
        s.report.plan = plan;
        if safe && mounted && !cancel.load(Ordering::Relaxed) {
            match crate::workspace::report_root(&image.root, r) {
                Ok(root) => {
                    if crate::workspace::readonly_boot() {
                        let required = image
                            .partitions
                            .iter()
                            .filter(|p| p.name != "Windows C")
                            .try_fold(64 * 1024 * 1024u64, |sum, p| {
                                p.end
                                    .checked_sub(p.start)?
                                    .checked_add(1)?
                                    .checked_mul(512)?
                                    .checked_add(sum)
                            });
                        s.check(
                            "ram-workspace",
                            "RAM workspace capacity",
                            "Reporting",
                            true,
                            "system partition backups and reserve",
                            || {
                                let bytes = required.ok_or("workspace size overflow")?;
                                crate::workspace::check_memory(bytes)?;
                                let output = checked(
                                    r,
                                    "df",
                                    &[
                                        "-B1",
                                        "--output=avail",
                                        root.to_str().ok_or("invalid workspace path")?,
                                    ],
                                    30,
                                )?;
                                let available = output
                                    .lines()
                                    .last()
                                    .and_then(|l| l.trim().parse::<u64>().ok())
                                    .ok_or("invalid workspace capacity")?;
                                if available < bytes {
                                    return Err("insufficient tmpfs space for backups".into());
                                }
                                Ok(format!("{available} bytes available on tmpfs"))
                            },
                        );
                    }
                    safe_report_root = Some(root);
                }
                Err(error) => s.check(
                    "workspace",
                    "RAM workspace",
                    "Reporting",
                    true,
                    "verified read-only boot media and writable RAM workspace",
                    || Err(error),
                ),
            }
        }
    }
    s.report.complete = !cancel.load(Ordering::Relaxed);
    s.report.commands = recorder.commands.lock().expect("command log").clone();
    if let Some(root) = safe_report_root {
        if let Err(e) = save_report(&root, &s.report) {
            s.check(
                "report",
                "Report storage",
                "Reporting",
                true,
                "writable report directory",
                || Err(e),
            );
        }
    } else {
        s.check(
            "report",
            "Report storage",
            "Reporting",
            true,
            "verified DATA and target separation",
            || Err("report not written because DATA/target separation was not established".into()),
        );
    }
    s.report
}

fn save_report(root: &Path, report: &Report) -> Result<(), String> {
    use std::io::Write;
    #[cfg(unix)]
    fn same_fs(root: &Path, path: &Path) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let a = std::fs::metadata(root).map_err(|e| e.to_string())?;
        let b = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if b.file_type().is_symlink() || a.dev() != b.dev() {
            return Err("report path is a symlink or separate filesystem".into());
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fn same_fs(_: &Path, _: &Path) -> Result<(), String> {
        Err("report storage requires Linux".into())
    }
    let backups = root.join("Backups");
    if backups.exists() {
        same_fs(root, &backups)?;
    }
    if backups.exists()
        && !backups
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(root)
    {
        return Err("unsafe Backups path".into());
    }
    std::fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
    let dir = backups.join("ValidationReports");
    if dir.exists() {
        same_fs(root, &dir)?;
    }
    if dir.exists()
        && !dir
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(root)
    {
        return Err("unsafe report directory".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dir = dir.canonicalize().map_err(|e| e.to_string())?;
    if !dir.starts_with(root) {
        return Err("report directory escapes DATA".into());
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(format!("{}.json", report.id)))
        .map_err(|e| e.to_string())?;
    f.write_all(report.json().as_bytes())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
