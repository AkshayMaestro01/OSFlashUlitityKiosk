//! Read-only source inspection and private-workspace image creation.
use crate::{
    command_runner::{checked, SystemRunner},
    disk::{self, Disk},
    image_catalog,
    image_creation::ImageName,
    validation,
};
use std::{
    fs::File,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Instant,
};

enum Update {
    Discovered(Result<Vec<Disk>, String>),
    Progress(String),
    Validated(Result<Vec<String>, String>),
    Captured(Result<PathBuf, String>),
}

pub struct Wizard {
    pub disks: Vec<Disk>,
    pub selected: Option<usize>,
    pub offset: usize,
    pub detail_offset: usize,
    pub name: String,
    pub lines: Vec<String>,
    pub busy: bool,
    pub started: Option<Instant>,
    pub completed: bool,
    pub storage: String,
    pub free_storage: String,
    pub log: Vec<String>,
    last_second: u64,
    fixture: Option<PathBuf>,
    validated: bool,
    tx: mpsc::Sender<Update>,
    rx: mpsc::Receiver<Update>,
    generation: u64,
    cancel: Arc<AtomicBool>,
}
impl Wizard {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            disks: vec![],
            selected: None,
            offset: 0,
            detail_offset: 0,
            name: String::new(),
            lines: vec![],
            busy: false,
            started: None,
            completed: false,
            storage: String::new(),
            free_storage: String::new(),
            log: Vec::new(),
            last_second: 0,
            fixture: std::env::var_os("OSFLASH_VIRTUAL_FIXTURE").map(PathBuf::from),
            validated: false,
            tx,
            rx,
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn reset(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.generation += 1;
        let (tx, rx) = mpsc::channel();
        *self = Self {
            tx,
            rx,
            generation: self.generation,
            ..Self::new()
        };
    }
    pub fn discover(&mut self) {
        self.reset();
        self.busy = true;
        self.lines = vec!["Discovering eligible source disks...".into()];
        let tx = self.tx.clone();
        let fixture = self.fixture.clone();
        thread::spawn(move || {
            let result = if let Some(base) = fixture {
                crate::image_creation::disposable_source(&base).map(|(path, bytes)| {
                    vec![Disk {
                        path: path.display().to_string(),
                        kernel: "fixture".into(),
                        major_minor: "".into(),
                        model: "Disposable virtual disk".into(),
                        serial: "TEST".into(),
                        wwn: String::new(),
                        bytes,
                        kind: "fixture".into(),
                        transport: "file".into(),
                        logical: 512,
                        physical: 512,
                        readonly: true,
                        raid_uuid: String::new(),
                    }]
                })
            } else {
                validation::discover()
            };
            let _ = tx.send(Update::Discovered(result));
        });
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(update) = self.rx.try_recv() {
            changed = true;
            if let Update::Progress(message) = update {
                if message.starts_with("Storage ") {
                    self.free_storage = message.clone();
                } else if message.starts_with("Workspace ") {
                    self.storage = message.clone();
                } else {
                    self.lines = vec![message.clone()];
                }
                if self.log.len() < 1000 {
                    self.log.push(message);
                }
                continue;
            }
            self.busy = false;
            match update {
                Update::Discovered(Ok(disks)) => {
                    self.disks = disks;
                    self.lines.clear();
                }
                Update::Discovered(Err(e)) | Update::Validated(Err(e)) => self.lines = vec![e],
                Update::Validated(Ok(lines)) => {
                    self.validated = true;
                    self.lines = lines;
                }
                Update::Captured(Ok(path)) => {
                    self.completed = true;
                    self.lines = vec![
                        "OS Image Created Successfully".into(),
                        path.display().to_string(),
                    ];
                }
                Update::Captured(Err(e)) => self.lines = vec![format!("Creation stopped: {e}")],
                Update::Progress(_) => unreachable!(),
            }
        }
        changed
    }
    pub fn valid_name(&self) -> bool {
        let catalog = self
            .fixture
            .as_ref()
            .map(|p| p.join("output/OSImages"))
            .unwrap_or_else(|| image_catalog::data_dir().join("OSImages"));
        ImageName::parse(&self.name)
            .and_then(|name| {
                if self.fixture.is_some() && !catalog.exists() {
                    Ok(())
                } else {
                    name.check_available(&catalog)
                }
            })
            .is_ok()
    }
    pub fn validate(&mut self) {
        let Some(disk) = self.selected.and_then(|i| self.disks.get(i)).cloned() else {
            return;
        };
        self.busy = true;
        self.validated = false;
        self.detail_offset = 0;
        self.lines = vec!["Inspecting source read-only...".into()];
        let tx = self.tx.clone();
        let cancel = self.cancel.clone();
        let fixture = self.fixture.clone();
        thread::spawn(move || {
            let result = if let Some(base) = fixture {
                crate::image_creation::preview_disposable(&base, cancel)
            } else if !optimized_capture() {
                crate::image_creation::preview_direct(&disk, cancel)
            } else {
                inspect(&disk, cancel, &|message| {
                    let _ = tx.send(Update::Progress(message.into()));
                })
            };
            let _ = tx.send(Update::Validated(result));
        });
    }
    pub fn can_create(&self) -> bool {
        self.validated && !self.busy && self.valid_name()
    }
    pub fn validation_passed(&self) -> bool {
        self.validated
    }
    pub fn is_fixture(&self) -> bool {
        self.fixture.is_some()
    }
    pub fn start_capture(&mut self) {
        if !self.can_create() {
            return;
        }
        let fixture = self.fixture.clone();
        let selected = self.selected.and_then(|i| self.disks.get(i)).cloned();
        let Ok(name) = ImageName::parse(&self.name) else {
            return;
        };
        self.busy = true;
        self.completed = false;
        self.started = Some(Instant::now());
        self.last_second = 0;
        self.detail_offset = 0;
        self.log.clear();
        self.storage.clear();
        self.free_storage.clear();
        self.lines = vec!["Starting read-only source capture...".into()];
        let tx = self.tx.clone();
        let cancel = self.cancel.clone();
        thread::spawn(move || {
            let mut progress = |s: &str| {
                let _ = tx.send(Update::Progress(s.into()));
            };
            let result = if let Some(base) = fixture {
                crate::image_creation::capture_disposable(&base, name, cancel, &mut progress)
            } else if let Some(disk) = selected {
                if !optimized_capture() {
                    crate::image_creation::capture_direct(&disk, name, cancel, &mut progress)
                } else {
                    inspect(&disk, cancel.clone(), &progress).and_then(|_| {
                        crate::image_creation::capture_physical(&disk, name, cancel, &mut progress)
                    })
                }
            } else {
                Err("No source disk selected".into())
            };
            let _ = tx.send(Update::Captured(result));
        });
    }
    pub fn cancel_capture(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn tick(&mut self) -> bool {
        let Some(started) = self.started else {
            return false;
        };
        if !self.busy {
            return false;
        }
        let second = started.elapsed().as_secs();
        if second != self.last_second {
            self.last_second = second;
            true
        } else {
            false
        }
    }
    pub fn cancel_work(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.tx = tx;
        self.rx = rx;
        self.cancel = Arc::new(AtomicBool::new(false));
        self.busy = false;
    }
    pub fn edit(&mut self, bytes: &[u8], keysym: u64) {
        if keysym == 0xff08 || keysym == 0xffff {
            self.name.pop();
        } else {
            for &b in bytes {
                if b.is_ascii() && !b.is_ascii_control() && self.name.len() < 120 {
                    self.name.push(b as char);
                }
            }
        }
    }
}

fn optimized_capture() -> bool {
    std::env::var_os("OSFLASH_OPTIMIZED_CAPTURE").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn inspect(
    selected: &Disk,
    cancel: Arc<AtomicBool>,
    progress: &dyn Fn(&str),
) -> Result<Vec<String>, String> {
    progress("Checking source identity and active use...");
    let runner = SystemRunner { cancelled: cancel };
    let nodes = disk::topology(&runner)?;
    let disk = disk::verify_identity(&runner, &nodes, selected)?;
    // Recheck protected disks and mounts immediately before opening the source.
    if !validation::discover()?.iter().any(|d| d == &disk) {
        return Err("Source is no longer eligible".into());
    }
    disk::active_use(&runner, &nodes, &disk)?;
    if disk.logical != 512 || disk.bytes % 512 != 0 {
        return Err("Only 512-byte logical sectors are supported".into());
    }
    let raid = validation::raid(&runner, &disk)?;
    let mut file = File::open(&disk.path).map_err(|e| format!("Read-only source: {e}"))?;
    let gpt = crate::image_creation::read_source_gpt(&mut file, disk.bytes)?;
    progress("Analyzing filesystem allocation and resize limits...");
    let mut lines = vec![
        format!("{} | {} bytes", disk.path, disk.bytes),
        format!("RAID: {raid}"),
    ];
    let mut parts = Vec::new();
    for (start, end, _) in &gpt {
        let bytes = end
            .checked_sub(*start)
            .and_then(|n| n.checked_add(1))
            .and_then(|n| n.checked_mul(512))
            .ok_or("Partition size overflow")?;
        parts.push((*start, bytes));
    }
    let mut nodes_by_start = std::collections::BTreeMap::new();
    for node in nodes
        .values()
        .filter(|n| n.parents.contains(&disk.path) && n.disk.kind == "part")
    {
        if node.fs.eq_ignore_ascii_case("bitlocker") {
            return Err("BitLocker detected. Decrypt Windows before imaging.".into());
        }
        let start = checked(
            &runner,
            "lsblk",
            &["--noheadings", "--output", "START", &node.disk.path],
            30,
        )?
        .trim()
        .parse::<u64>()
        .map_err(|_| "Cannot read partition start")?;
        if nodes_by_start.insert(start, node).is_some() {
            return Err("Duplicate partition start".into());
        }
    }
    if nodes_by_start.len() != parts.len() {
        return Err("Partition topology changed".into());
    }
    let node_at = |i: usize| -> Result<&disk::Node, String> {
        nodes_by_start
            .get(&parts[i].0)
            .copied()
            .ok_or_else(|| "Partition topology mismatch".into())
    };
    if !node_at(0)?.fs.eq_ignore_ascii_case("vfat") {
        return Err("EFI must be FAT32".into());
    }
    let efi_used = crate::image_creation::source_fat_used(
        &mut file,
        parts[0].0.checked_mul(512).ok_or("Offset overflow")?,
        parts[0].1,
    )?;
    let windows = ntfs_info(&runner, node_at(2)?, parts[2].1, true, false)?;
    let data = if parts.len() == 5 {
        Some(ntfs_info(&runner, node_at(3)?, parts[3].1, false, false)?)
    } else {
        None
    };
    let recovery_index = parts.len() - 1;
    let recovery = ntfs_info(
        &runner,
        node_at(recovery_index)?,
        parts[recovery_index].1,
        false,
        true,
    )?;
    let win_min = windows
        .1
        .checked_add(64 * 1048576 + 1048575)
        .map(|n| n / 1048576 * 1048576)
        .ok_or("Size overflow")?
        .min(parts[2].1);
    checked(
        &runner,
        "ntfsresize",
        &[
            "--no-action",
            "--no-progress-bar",
            "--size",
            &win_min.to_string(),
            &node_at(2)?.disk.path,
        ],
        3600,
    )?;
    let data_bound = data.as_ref().map_or(Ok(0), |d| {
        // NTFSCLONE stores allocated clusters plus sparse-run metadata.
        // Allow 3.125% overhead and a fixed reserve for the image header.
        d.0.checked_add(d.0 / 32)
            .and_then(|n| n.checked_add(16 * 1048576))
            .ok_or("Data bound overflow")
    })?;
    let input = crate::image_creation::LayoutInput {
        efi_bytes: parts[0].1,
        msr_bytes: parts[1].1,
        windows_source_bytes: parts[2].1,
        windows_min_bytes: win_min,
        recovery_bytes: parts[recovery_index].1,
        data_backup_bound: data_bound,
        used: crate::image_creation::Usage {
            efi: efi_used,
            msr: parts[1].1,
            windows: windows.0,
            data: data.as_ref().map_or(0, |d| d.0),
            recovery: recovery.0,
        },
    };
    let plan = crate::image_creation::plan(&input)?;
    progress("Checking destination and temporary storage...");
    if checked(&runner, "id", &["-u"], 30)?.trim() != "0" {
        return Err("Root privileges required".into());
    }
    if std::env::consts::ARCH != "x86_64" {
        return Err("x86_64 is required".into());
    }
    let data_root = image_catalog::data_dir()
        .canonicalize()
        .map_err(|e| format!("DATA: {e}"))?;
    let data_path = data_root.to_str().ok_or("Invalid DATA path")?;
    let mount = checked(
        &runner,
        "findmnt",
        &[
            "--json",
            "--mountpoint",
            data_path,
            "--output",
            "SOURCE,TARGET,FSTYPE,OPTIONS",
        ],
        30,
    )?;
    let mount = crate::json::parse(&mount)?;
    let fs = mount
        .get("filesystems")
        .array()
        .and_then(|a| a.first())
        .ok_or("DATA is not mounted")?;
    let options = fs
        .get("options")
        .str()
        .ok_or("Missing DATA mount options")?;
    if fs.get("target").str() != Some(data_path) || !crate::workspace::option_present(options, "rw")
    {
        return Err("DATA must be mounted writable to create an image".into());
    }
    let temp = std::env::var_os("OSFLASH_WORK_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/var/tmp"))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    crate::workspace::check_capture_backing(&runner, &nodes, &data_root, &temp)?;
    let temp_path = temp.to_str().ok_or("Invalid temporary path")?;
    let temp_fs = checked(
        &runner,
        "findmnt",
        &["-n", "-T", temp_path, "-o", "FSTYPE"],
        30,
    )?;
    if temp_fs.trim() != "ext4" {
        return Err("Temporary workspace must be on native ext4".into());
    }
    let available = |path: &str| -> Result<u64, String> {
        checked(&runner, "df", &["-B1", "--output=avail", path], 30)?
            .lines()
            .find_map(|s| s.trim().parse().ok())
            .ok_or_else(|| "Cannot determine available space".into())
    };
    let temp_bound = input
        .used
        .windows
        .checked_add(input.used.data)
        .and_then(|n| n.checked_mul(3))
        .and_then(|n| n.checked_add(64 * 1048576))
        .ok_or("Workspace overflow")?;
    let data_free = available(data_path)?;
    let temp_free = available(temp_path)?;
    let data_device = fs.get("source").str().ok_or("Missing DATA source")?;
    let temp_device = checked(
        &runner,
        "findmnt",
        &["-n", "-T", temp_path, "-o", "SOURCE"],
        30,
    )?;
    if data_device == temp_device.trim() {
        crate::image_creation::check_storage(
            data_free,
            plan.estimated_payload_bytes,
            temp_bound,
            256 * 1048576,
        )?;
    } else {
        crate::image_creation::check_storage(
            data_free,
            plan.estimated_payload_bytes,
            0,
            256 * 1048576,
        )?;
        crate::image_creation::check_storage(temp_free, 0, temp_bound, 256 * 1048576)?;
    }
    let fresh = disk::topology(&runner)?;
    disk::verify_identity(&runner, &fresh, &disk)?;
    disk::active_use(&runner, &fresh, &disk)?;
    lines.push(format!("Windows used {} / {} bytes", windows.0, parts[2].1));
    lines.push(format!("Data used {} bytes", input.used.data));
    lines.push(format!("RAW estimate {} bytes", plan.raw_bytes));
    lines.push(format!(
        "Payload bound {} bytes",
        plan.estimated_payload_bytes
    ));
    lines.push(format!("Maximum {} bytes", plan.maximum_payload_bytes));
    lines.push(format!("Workspace bound {temp_bound} bytes"));
    lines.push(format!("DATA free {data_free} bytes"));
    lines.push(format!("Workspace free {temp_free} bytes"));
    lines.push(format!("Windows resize minimum {} bytes", windows.1));
    if let Some((_, minimum)) = data {
        lines.push(format!("Data resize minimum {minimum} bytes"));
    }
    for (i, (start, bytes)) in parts.iter().enumerate() {
        lines.push(format!(
            "Partition {}: LBA {} | {} bytes",
            i + 1,
            start,
            bytes
        ));
    }
    lines.push("Read-only inspection completed.".into());
    if parts.len() != 5 {
        return Err(
            "Physical capture requires EFI, MSR, Windows, Data and Recovery partitions.".into(),
        );
    }
    if std::env::var_os("OSFLASH_STORAGE_POLICY").is_none() {
        return Err(
            "Set OSFLASH_STORAGE_POLICY to an operator-approved storage policy JSON file.".into(),
        );
    }
    lines.push("Ready to create an image from the read-only source.".into());
    Ok(lines)
}

fn ntfs_info(
    r: &SystemRunner,
    node: &disk::Node,
    bytes: u64,
    windows: bool,
    unchanged_recovery: bool,
) -> Result<(u64, u64), String> {
    if !node.fs.eq_ignore_ascii_case("ntfs") {
        return Err("Expected NTFS filesystem".into());
    }
    let info = checked(r, "ntfsinfo", &["-m", &node.disk.path], 60).map_err(|e| {
        if e.to_ascii_lowercase().contains("scheduled for check") {
            format!(
                "{}: Windows has scheduled an NTFS check. Boot Windows, run chkdsk on this volume, allow it to finish, then fully shut down and retry.",
                node.disk.path
            )
        } else {
            e
        }
    })?;
    let flags = info
        .lines()
        .find_map(|s| s.trim().strip_prefix("Volume Flags:"))
        .and_then(|s| s.split_whitespace().next())
        .ok_or("Cannot read NTFS flags")?;
    // Recovery is copied byte-for-byte and is never resized. Some Windows
    // recovery volumes carry 0x0080, whose meaning is not established.
    if flags != "0x0000" && !(unchanged_recovery && flags == "0x0080") {
        return Err(format!(
            "{}: NTFS volume flags {flags}. {}",
            node.disk.path,
            if u16::from_str_radix(flags.trim_start_matches("0x"), 16)
                .is_ok_and(|bits| bits & 1 != 0)
            {
                "Dirty bit set. Check the volume in Windows and fully shut down."
            } else {
                "Nonzero flags require review before resizing."
            }
        ));
    }
    let number = |key: &str| -> Result<u64, String> {
        info.lines()
            .find_map(|s| s.trim().strip_prefix(key))
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("Missing {key}"))
    };
    let cluster = number("Cluster Size:")?;
    let total = number("Volume Size in Clusters:")?;
    let free = number("Free Clusters:")?;
    if cluster == 0 || free > total || total.checked_mul(cluster).is_none_or(|n| n > bytes) {
        return Err("Invalid NTFS allocation geometry".into());
    }
    if windows {
        let listing = checked(r, "ntfsls", &["-a", "-s", "-p", "/", &node.disk.path], 60)?;
        if listing
            .lines()
            .any(|s| s.trim().eq_ignore_ascii_case("hiberfil.sys"))
        {
            return Err("Hibernation file present. Disable Fast Startup and hibernation, then shut down fully.".into());
        }
        let system = checked(
            r,
            "ntfsls",
            &["-a", "-s", "-p", "/Windows/System32", &node.disk.path],
            60,
        )?;
        if !system
            .lines()
            .any(|s| s.trim().eq_ignore_ascii_case("winload.efi"))
        {
            return Err("Windows boot loader not found".into());
        }
    }
    let minimum = if unchanged_recovery {
        bytes
    } else {
        let resize = checked(
            r,
            "ntfsresize",
            &["--info", "--no-progress-bar", &node.disk.path],
            3600,
        )?;
        resize
            .lines()
            .find_map(|s| s.trim().strip_prefix("You might resize at "))
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse().ok())
            .ok_or("Missing NTFS resize minimum")?
    };
    let volume = total.checked_mul(cluster).ok_or("NTFS size overflow")?;
    let used = (total - free)
        .checked_mul(cluster)
        .and_then(|n| n.checked_add(if bytes - volume >= 512 { 512 } else { 0 }))
        .ok_or("NTFS size overflow")?;
    Ok((used, minimum))
}
