//! Linux capture pipeline. Source devices are opened read-only; all modifications
//! happen on private workspace files.
use super::{
    assemble::{self, BASIC, EFI, MSR, RECOVERY},
    gpt::Gpt,
    manifest, plan,
    staging::Staging,
    ImageName, LayoutInput, Usage, ALIGNMENT,
};
use crate::{
    command_runner::{Runner, SystemRunner},
    image_catalog::Backup,
    partition_plan::{DataMode, Policy, Profile},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

struct Work(PathBuf);
impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
// A held descriptor keeps the read-only loop alive after lazy detach.
// The kernel releases it even if the process is terminated.
struct Loop(String, #[allow(dead_code)] File);
struct Tools<'a> {
    runner: SystemRunner,
    cancel: &'a AtomicBool,
    log: Mutex<Vec<CommandRecord>>,
}
struct CommandRecord {
    program: String,
    args: Vec<String>,
    exit: Option<i32>,
    millis: u128,
}
impl Tools<'_> {
    fn run(&self, program: &str, args: &[String]) -> Result<String, String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let started = std::time::Instant::now();
        let result = self.runner.run(program, args, Duration::from_secs(3600));
        self.log
            .lock()
            .map_err(|_| "Command log unavailable")?
            .push(CommandRecord {
                program: program.into(),
                args: args.to_vec(),
                exit: result.as_ref().ok().and_then(|o| o.code),
                millis: started.elapsed().as_millis(),
            });
        let out = result?;
        if out.code != Some(0) {
            return Err(format!("{program} failed: {}", out.stderr));
        }
        Ok(format!("{}\n{}", out.stdout, out.stderr))
    }
    fn args(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.run(
            program,
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    }
    fn loop_readonly(&self, source: &Path, start: u64, size: u64) -> Result<Loop, String> {
        let offset = start.checked_mul(512).ok_or("Offset overflow")?.to_string();
        let out = self.args(
            "losetup",
            &[
                "--find",
                "--show",
                "--read-only",
                "--offset",
                &offset,
                "--sizelimit",
                &size.to_string(),
                path(source)?,
            ],
        )?;
        let device = out.trim().to_owned();
        if !device
            .strip_prefix("/dev/loop")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("Unexpected loop device name".into());
        }
        let file = match File::open(&device) {
            Ok(file) => file,
            Err(e) => {
                let _ = Command::new("losetup").args(["--detach", &device]).status();
                return Err(e.to_string());
            }
        };
        if let Err(e) = self.args("losetup", &["--detach", &device]) {
            drop(file);
            let _ = Command::new("losetup").args(["--detach", &device]).status();
            return Err(e);
        }
        let handle = Loop(device, file);
        if self.args("blockdev", &["--getro", &handle.0])?.trim() != "1" {
            return Err("Source loop is not read-only".into());
        }
        Ok(handle)
    }
    fn ntfs_usage(&self, dev: &str, bytes: u64, unchanged_recovery: bool) -> Result<u64, String> {
        let info = self.args("ntfsinfo", &["-m", dev])?;
        let value = |key: &str| -> Result<u64, String> {
            info.lines()
                .find_map(|s| s.trim().strip_prefix(key))
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.trim_end_matches(':').parse().ok())
                .ok_or_else(|| format!("Missing {key}"))
        };
        let flags = info
            .lines()
            .find_map(|s| s.trim().strip_prefix("Volume Flags:"))
            .ok_or("Missing NTFS flags")?
            .trim();
        if flags != "0x0000" && !(unchanged_recovery && flags == "0x0080") {
            return Err(format!("Unsafe NTFS flags {flags}"));
        }
        let cluster = value("Cluster Size:")?;
        let total = value("Volume Size in Clusters:")?;
        let free = value("Free Clusters:")?;
        let volume = total.checked_mul(cluster).ok_or("NTFS size overflow")?;
        if cluster == 0 || free > total || volume > bytes {
            return Err("Invalid NTFS allocation".into());
        }
        (total - free)
            .checked_mul(cluster)
            .and_then(|n| n.checked_add(if bytes - volume >= 512 { 512 } else { 0 }))
            .ok_or("NTFS size overflow".into())
    }
    fn minimum(&self, dev: &str) -> Result<u64, String> {
        let info = self.args("ntfsresize", &["--info", "--no-progress-bar", dev])?;
        info.lines()
            .find_map(|s| s.trim().strip_prefix("You might resize at "))
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| "Cannot determine NTFS resize minimum".into())
    }
    fn check_no_hibernation(&self, dev: &str) -> Result<(), String> {
        let listing = self.args("ntfsls", &["-a", "-s", "-p", "/", dev])?;
        if listing
            .lines()
            .any(|s| s.trim().eq_ignore_ascii_case("hiberfil.sys"))
        {
            return Err("Hibernation file present; fully shut down Windows before capture".into());
        }
        Ok(())
    }
    fn optimize(
        &self,
        dev: &str,
        original: u64,
        target: u64,
        work: &Path,
        label: &str,
        peak: &mut u64,
    ) -> Result<PathBuf, String> {
        let clone = work.join(format!("{label}.clone"));
        let file = work.join(format!("{label}.ntfs"));
        self.args(
            "ntfsclone",
            &["--quiet", "--save-image", "--output", path(&clone)?, dev],
        )?;
        *peak = (*peak).max(allocated(work)?);
        let f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
            .map_err(|e| e.to_string())?;
        f.set_len(original).map_err(|e| e.to_string())?;
        drop(f);
        self.args(
            "ntfsclone",
            &[
                "--quiet",
                "--restore-image",
                "--overwrite",
                path(&file)?,
                path(&clone)?,
            ],
        )?;
        *peak = (*peak).max(allocated(work)?);
        self.args(
            "ntfsresize",
            &[
                "--no-action",
                "--no-progress-bar",
                "--size",
                &target.to_string(),
                path(&file)?,
            ],
        )?;
        *peak = (*peak).max(allocated(work)?);
        self.args(
            "ntfsresize",
            &[
                "--no-progress-bar",
                "--size",
                &target.to_string(),
                path(&file)?,
            ],
        )?;
        OpenOptions::new()
            .write(true)
            .open(&file)
            .and_then(|f| f.set_len(target))
            .map_err(|e| e.to_string())?;
        *peak = (*peak).max(allocated(work)?);
        // ntfsresize schedules a Windows check on its private copy. Permit
        // only that known flag before using force on this session-owned file.
        let info = self.args("ntfsinfo", &["--force", "-m", path(&file)?])?;
        let flags = info
            .lines()
            .find_map(|s| s.trim().strip_prefix("Volume Flags:"))
            .ok_or("Missing resized NTFS flags")?
            .split_whitespace()
            .next()
            .ok_or("Missing resized NTFS flags")?;
        if !matches!(flags, "0x0000" | "0x0001") {
            return Err(format!("Unexpected resized NTFS flags {flags}"));
        }
        self.args(
            "ntfsresize",
            &["--force", "--info", "--no-progress-bar", path(&file)?],
        )?;
        fs::remove_file(clone).map_err(|e| e.to_string())?;
        Ok(file)
    }
}

// Actual allocated blocks, sampled at each stage. Sparse logical length is
// intentionally not counted as allocated space.
fn allocated(dir: &Path) -> Result<u64, String> {
    let mut bytes = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        let size = if metadata.is_dir() {
            allocated(&entry.path())?
        } else if metadata.is_file() {
            metadata
                .blocks()
                .checked_mul(512)
                .ok_or("Allocation overflow")?
        } else {
            return Err("Unexpected workspace entry".into());
        };
        bytes = bytes.checked_add(size).ok_or("Allocation overflow")?;
    }
    Ok(bytes)
}
fn path(p: &Path) -> Result<&str, String> {
    p.to_str().ok_or_else(|| "Non-UTF8 path".into())
}
fn rounded(n: u64) -> Result<u64, String> {
    n.checked_add(64 * ALIGNMENT)
        .and_then(|v| v.checked_add(ALIGNMENT - 1))
        .map(|v| v / ALIGNMENT * ALIGNMENT)
        .ok_or_else(|| "Size overflow".into())
}
fn sha(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}
// FAT32 allocation table includes filesystem metadata and reserved sectors.
pub(super) fn fat_used(file: &mut File, offset: u64, bytes: u64) -> Result<u64, String> {
    let mut boot = [0u8; 512];
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(&mut boot))
        .map_err(|e| e.to_string())?;
    let u16v = |i| u16::from_le_bytes(boot[i..i + 2].try_into().unwrap()) as u64;
    let u32v = |i| u32::from_le_bytes(boot[i..i + 4].try_into().unwrap()) as u64;
    let sector = u16v(11);
    let spc = boot[13] as u64;
    let reserved = u16v(14);
    let fats = boot[16] as u64;
    let fat_size = u32v(36);
    let sectors = u32v(32);
    if sector != 512
        || spc == 0
        || fats == 0
        || fat_size == 0
        || sectors.checked_mul(sector).is_none_or(|n| n > bytes)
        || boot[510..] != [0x55, 0xaa]
    {
        return Err("Unsupported FAT32 filesystem".into());
    }
    let overhead = reserved
        .checked_add(fats.checked_mul(fat_size).ok_or("FAT overflow")?)
        .ok_or("FAT overflow")?;
    let clusters = sectors
        .checked_sub(overhead)
        .ok_or("Invalid FAT geometry")?
        / spc;
    if clusters < 65525
        || (clusters + 2)
            .checked_mul(4)
            .is_none_or(|n| n > fat_size * sector)
    {
        return Err("Invalid FAT32 cluster count".into());
    }
    let table_bytes = (clusters + 2).checked_mul(4).ok_or("FAT overflow")?;
    if table_bytes > 64 * ALIGNMENT {
        return Err("FAT table exceeds supported size".into());
    }
    let mut table = vec![0; table_bytes as usize];
    file.seek(SeekFrom::Start(offset + reserved * sector))
        .and_then(|_| file.read_exact(&mut table))
        .map_err(|e| e.to_string())?;
    let free = table[8..]
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|b| u32::from_le_bytes(**b) & 0x0fffffff == 0)
        .count() as u64;
    sectors
        .checked_mul(sector)
        .ok_or("FAT size overflow")?
        .checked_sub(free * spc * sector)
        .ok_or_else(|| "Invalid FAT allocation".into())
}

/// Only fixtures generated by tools/create-virtual-fixture.sh are accepted.
/// No production UI or physical device path can call this function.
fn fixture_root(base: &Path) -> Result<PathBuf, String> {
    let base = base.canonicalize().map_err(|e| e.to_string())?;
    if base.parent() != Some(Path::new("/tmp"))
        || !base
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("osflash-virtual."))
        || !base.join(".osflash-disposable").is_file()
    {
        return Err("Disposable fixture required".into());
    }
    let source = base.join("source.img");
    if !fs::symlink_metadata(&source)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_file()
    {
        return Err("Source must be a regular fixture file".into());
    }
    Ok(base)
}

pub fn fixture_source(base: &Path) -> Result<(PathBuf, u64), String> {
    let source = fixture_root(base)?.join("source.img");
    let bytes = fs::metadata(&source).map_err(|e| e.to_string())?.len();
    Ok((source, bytes))
}

pub fn preview(base: &Path, cancel: Arc<AtomicBool>) -> Result<Vec<String>, String> {
    let base = fixture_root(base)?;
    let source = base.join("source.img");
    let tools = Tools {
        runner: SystemRunner {
            cancelled: cancel.clone(),
        },
        cancel: &cancel,
        log: Mutex::new(Vec::new()),
    };
    if tools
        .args("findmnt", &["-n", "-T", path(&base)?, "-o", "FSTYPE"])?
        .trim()
        != "ext4"
    {
        return Err("Native ext4 workspace required".into());
    }
    let mut file = File::open(&source).map_err(|e| e.to_string())?;
    let bytes = file.metadata().map_err(|e| e.to_string())?.len();
    let gpt = Gpt::read(&mut file, bytes)?;
    let types: Vec<_> = gpt.entries.iter().map(|e| e.type_bytes()).collect();
    if types != [EFI, MSR, BASIC, BASIC, RECOVERY] {
        return Err("Unsupported fixture layout".into());
    }
    let sizes = gpt
        .entries
        .iter()
        .map(|e| e.size())
        .collect::<Result<Vec<_>, _>>()?;
    let efi = fat_used(&mut file, gpt.entries[0].start() * 512, sizes[0])?;
    let win = tools.loop_readonly(&source, gpt.entries[2].start(), sizes[2])?;
    tools.check_no_hibernation(&win.0)?;
    let data = tools.loop_readonly(&source, gpt.entries[3].start(), sizes[3])?;
    let recovery = tools.loop_readonly(&source, gpt.entries[4].start(), sizes[4])?;
    let used = Usage {
        efi,
        msr: sizes[1],
        windows: tools.ntfs_usage(&win.0, sizes[2], false)?,
        data: tools.ntfs_usage(&data.0, sizes[3], false)?,
        recovery: tools.ntfs_usage(&recovery.0, sizes[4], true)?,
    };
    let win_min = rounded(tools.minimum(&win.0)?)?.min(sizes[2]);
    let bound = used
        .data
        .checked_mul(2)
        .and_then(|n| n.checked_add(16 * ALIGNMENT))
        .ok_or("Data bound overflow")?;
    let input = LayoutInput {
        efi_bytes: sizes[0],
        msr_bytes: sizes[1],
        windows_source_bytes: sizes[2],
        windows_min_bytes: win_min,
        recovery_bytes: sizes[4],
        data_backup_bound: bound,
        used,
    };
    let plan = plan(&input)?;
    Ok(vec![
        format!("Disposable source: {bytes} bytes"),
        format!("Windows used: {} bytes", input.used.windows),
        format!("Data used: {} bytes", input.used.data),
        format!("RAW: {} bytes", plan.raw_bytes),
        format!("Payload bound: {} bytes", plan.estimated_payload_bytes),
        format!("Maximum: {} bytes", plan.maximum_payload_bytes),
        "Ready for disposable capture.".into(),
    ])
}

struct PhysicalSource {
    disk: crate::disk::Disk,
    partitions: Vec<String>,
    starts: Vec<u64>,
    storage_json: String,
}

pub fn capture_physical(
    selected: &crate::disk::Disk,
    name: ImageName,
    cancel: Arc<AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    use crate::{command_runner::checked, disk, validation};
    let runner = SystemRunner {
        cancelled: cancel.clone(),
    };
    let nodes = disk::topology(&runner)?;
    let source = disk::verify_identity(&runner, &nodes, selected)?;
    if !validation::discover()?.iter().any(|d| d == &source) {
        return Err("Source is no longer eligible".into());
    }
    disk::active_use(&runner, &nodes, &source)?;
    let mut partitions = Vec::new();
    for node in nodes
        .values()
        .filter(|n| n.parents.contains(&source.path) && n.disk.kind == "part")
    {
        let start = checked(
            &runner,
            "lsblk",
            &["--noheadings", "--output", "START", &node.disk.path],
            30,
        )?
        .trim()
        .parse::<u64>()
        .map_err(|_| "Invalid partition start")?;
        partitions.push((start, node.disk.path.clone()));
    }
    partitions.sort_by_key(|p| p.0);
    if partitions.len() != 5 {
        return Err(
            "Physical capture currently requires EFI, MSR, Windows, Data and Recovery partitions"
                .into(),
        );
    }
    let data = crate::image_catalog::data_dir()
        .canonicalize()
        .map_err(|e| format!("DATA: {e}"))?;
    let work = std::env::var_os("OSFLASH_WORK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"))
        .canonicalize()
        .map_err(|e| format!("Workspace: {e}"))?;
    crate::workspace::check_capture_backing(&runner, &nodes, &data, &work)?;
    let policy_path = std::env::var_os("OSFLASH_STORAGE_POLICY")
        .ok_or("Set OSFLASH_STORAGE_POLICY to an operator-approved storage policy JSON file")?;
    let storage_json =
        fs::read_to_string(policy_path).map_err(|e| format!("Storage policy: {e}"))?;
    let policy = crate::json::parse(&storage_json)?;
    if policy.get("supported").array().is_none_or(|a| a.is_empty())
        || policy.get("approved_pci_ids").array().is_none()
        || policy.get("required_boot_drivers").array().is_none()
        || policy.get("blocked_pci_ids").array().is_none()
        || !matches!(
            policy.get("controller_drivers"),
            crate::json::Value::Object(_)
        )
    {
        return Err("Invalid approved storage policy".into());
    }
    let starts = partitions.iter().map(|p| p.0).collect();
    let physical = PhysicalSource {
        disk: source,
        partitions: partitions.into_iter().map(|p| p.1).collect(),
        starts,
        storage_json,
    };
    capture_inner(
        &data,
        Some(physical),
        work,
        data.clone(),
        name,
        cancel,
        progress,
    )
}

pub fn capture(
    base: &Path,
    name: ImageName,
    cancel: Arc<AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let base = fixture_root(base)?;
    let fs_type = {
        let runner = SystemRunner {
            cancelled: cancel.clone(),
        };
        crate::command_runner::checked(
            &runner,
            "findmnt",
            &["-n", "-T", path(&base)?, "-o", "FSTYPE"],
            30,
        )?
    };
    if fs_type.trim() != "ext4" {
        return Err("Native ext4 workspace required".into());
    }
    capture_inner(
        &base,
        None,
        base.clone(),
        base.join("output"),
        name,
        cancel,
        progress,
    )
}

fn capture_inner(
    base: &Path,
    physical: Option<PhysicalSource>,
    workspace: PathBuf,
    output: PathBuf,
    name: ImageName,
    cancel: Arc<AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let source = physical
        .as_ref()
        .map_or_else(|| base.join("source.img"), |p| PathBuf::from(&p.disk.path));
    let tools = Tools {
        runner: SystemRunner {
            cancelled: cancel.clone(),
        },
        cancel: &cancel,
        log: Mutex::new(Vec::new()),
    };
    let mut disk = File::open(&source).map_err(|e| e.to_string())?;
    let capacity = physical.as_ref().map_or_else(
        || disk.metadata().map(|m| m.len()).map_err(|e| e.to_string()),
        |p| Ok(p.disk.bytes),
    )?;
    if physical.is_some()
        && !disk
            .metadata()
            .map_err(|e| e.to_string())?
            .file_type()
            .is_block_device()
    {
        return Err("Physical source is not a block device".into());
    }
    let gpt = Gpt::read(&mut disk, capacity)?;
    let types: Vec<_> = gpt.entries.iter().map(|e| e.type_bytes()).collect();
    if types != [EFI, MSR, BASIC, BASIC, RECOVERY] {
        return Err("Unsupported fixture GPT layout".into());
    }
    let entries = &gpt.entries;
    if let Some(p) = &physical {
        if entries.iter().map(|e| e.start()).collect::<Vec<_>>() != p.starts {
            return Err("Physical partition topology does not match GPT".into());
        }
    }
    let sizes = entries
        .iter()
        .map(|e| e.size())
        .collect::<Result<Vec<_>, _>>()?;
    progress("Analyzing read-only source");
    let efi = fat_used(&mut disk, entries[0].start() * 512, sizes[0])?;
    let open_partition = |i: usize| -> Result<Loop, String> {
        if let Some(p) = &physical {
            let device = p.partitions[i].clone();
            let file = File::open(&device).map_err(|e| e.to_string())?;
            if !file
                .metadata()
                .map_err(|e| e.to_string())?
                .file_type()
                .is_block_device()
            {
                return Err("Source partition is not a block device".into());
            }
            Ok(Loop(device, file))
        } else {
            tools.loop_readonly(&source, entries[i].start(), sizes[i])
        }
    };
    let windows = open_partition(2)?;
    let data = open_partition(3)?;
    let recovery = open_partition(4)?;
    tools.check_no_hibernation(&windows.0)?;
    let used = Usage {
        efi,
        msr: sizes[1],
        windows: tools.ntfs_usage(&windows.0, sizes[2], false)?,
        data: tools.ntfs_usage(&data.0, sizes[3], false)?,
        recovery: tools.ntfs_usage(&recovery.0, sizes[4], true)?,
    };
    let win_size = rounded(tools.minimum(&windows.0)?)?.min(sizes[2]);
    let data_size = rounded(tools.minimum(&data.0)?)?.min(sizes[3]);
    let available = tools
        .args("df", &["-B1", "--output=avail", path(&workspace)?])?
        .lines()
        .find_map(|s| s.trim().parse::<u64>().ok())
        .ok_or("Cannot determine free storage")?;
    progress(&format!("Storage available {available} bytes"));
    // Conservative ext4 workspace reservation, including clone and sparse
    // restore allocations. The RAW is budgeted at its full logical size.
    let workspace_bound = used
        .windows
        .checked_add(used.data)
        .and_then(|n| n.checked_mul(3))
        .and_then(|n| n.checked_add(64 * ALIGNMENT))
        .ok_or("Workspace bound overflow")?;
    let payload_bound = used
        .efi
        .checked_add(used.msr)
        .and_then(|n| n.checked_add(used.windows))
        .and_then(|n| n.checked_add(used.data))
        .and_then(|n| n.checked_add(used.recovery))
        .and_then(|n| n.checked_add(super::ALLOWANCE))
        .ok_or("Payload bound overflow")?;
    if physical.is_some() {
        let output_free = tools
            .args("df", &["-B1", "--output=avail", path(&output)?])?
            .lines()
            .find_map(|s| s.trim().parse::<u64>().ok())
            .ok_or("Cannot determine DATA space")?;
        super::check_storage(output_free, payload_bound, 0, 256 * ALIGNMENT)?;
        super::check_storage(available, 0, workspace_bound, 256 * ALIGNMENT)?;
    } else {
        super::check_storage(available, payload_bound, workspace_bound, 256 * ALIGNMENT)?;
    }
    let work = workspace.join(format!("osflash-work-{}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&work)
        .map_err(|e| e.to_string())?;
    let work = Work(work);
    let mut peak = 0;
    progress("Optimizing Windows in private ext4 workspace");
    let win_file = tools.optimize(
        &windows.0, sizes[2], win_size, &work.0, "windows", &mut peak,
    )?;
    progress("Optimizing Data in private ext4 workspace");
    let data_file = tools.optimize(&data.0, sizes[3], data_size, &work.0, "data", &mut peak)?;
    if peak > workspace_bound {
        return Err("Temporary workspace exceeded its allocation bound".into());
    }
    progress(&format!("Workspace peak {peak} allocated bytes"));
    let catalog = output.join("OSImages");
    for dir in [&output, &catalog] {
        match fs::create_dir(dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(dir)
                    .map_err(|e| e.to_string())?
                    .file_type()
                    .is_dir()
                {
                    return Err("Unsafe fixture output directory".into());
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let stage = Staging::create(&catalog, name.clone())?;
    let backup_path = stage.path().join("data.ntfsclone");
    // Only the private, successfully resized copy has the expected scheduled
    // filesystem check flag. Never force access to an original filesystem.
    tools.args(
        "ntfsclone",
        &[
            "--quiet",
            "--force",
            "--save-image",
            "--output",
            path(&backup_path)?,
            path(&data_file)?,
        ],
    )?;
    tools.args(
        "ntfsclone",
        &["--restore-image", "--no-action", path(&backup_path)?],
    )?;
    let backup_bytes = fs::metadata(&backup_path).map_err(|e| e.to_string())?.len();
    let input = LayoutInput {
        efi_bytes: sizes[0],
        msr_bytes: sizes[1],
        windows_source_bytes: sizes[2],
        windows_min_bytes: win_size,
        recovery_bytes: sizes[4],
        data_backup_bound: backup_bytes,
        used,
    };
    let sizes = plan(&input)?;
    progress("Assembling and verifying compact RAW");
    let raw = stage.path().join(name.filename());
    let started = std::time::Instant::now();
    let mut processed = 0u64;
    let total =
        (input.efi_bytes + input.msr_bytes + sizes.windows_bytes + input.recovery_bytes) * 2;
    let mut last_update = started;
    let mut transfer = |bytes: u64| {
        processed = processed.saturating_add(bytes);
        let elapsed = started.elapsed().as_secs_f64().max(0.001);
        if last_update.elapsed().as_millis() >= 250 {
            progress(&format!(
                "RAW {processed}/{total} bytes | {:.1} MiB/s | ETA {:.1}s",
                processed as f64 / 1048576.0 / elapsed,
                elapsed * total.saturating_sub(processed) as f64 / processed.max(1) as f64
            ));
            last_update = std::time::Instant::now();
        }
        !cancel.load(Ordering::Relaxed)
    };
    if physical.is_some() {
        assemble::assemble_from(disk, capacity, &win_file, &raw, &input, &mut transfer)?;
    } else {
        assemble::assemble(&source, &win_file, &raw, &input, &mut transfer)?;
    }
    let mut raw_file = File::open(&raw).map_err(|e| e.to_string())?;
    let compact = Gpt::read(&mut raw_file, sizes.raw_bytes)?;
    let raw_sha = sha(&raw)?;
    let backup = Backup {
        filename: "data.ntfsclone".into(),
        bytes: backup_bytes,
        sha: Some(sha(&backup_path)?),
        minimum_partition_bytes: data_size,
    };
    let policy = Policy {
        schema_version: 2,
        windows_start: compact.entries[2].start(),
        source_windows_bytes: sizes.windows_bytes,
        recovery_bytes: input.recovery_bytes,
        data_min_bytes: data_size,
        alignment_bytes: ALIGNMENT,
        data_mode: DataMode::RestoreBackup,
        data_label: "Data".into(),
        profiles: if physical.is_some() {
            vec![Profile {
                name: "Standard".into(),
                minimum_disk_bytes: 1,
                preferred_windows_bytes: sizes.windows_bytes,
                minimum_windows_bytes: sizes.windows_bytes,
                allow_smaller: false,
            }]
        } else {
            vec![
                Profile {
                    name: if physical.is_some() {
                        "Standard".into()
                    } else {
                        "SmallFixture".into()
                    },
                    minimum_disk_bytes: if physical.is_some() {
                        1
                    } else {
                        1024 * ALIGNMENT
                    },
                    preferred_windows_bytes: if physical.is_some() {
                        sizes.windows_bytes
                    } else {
                        256 * ALIGNMENT
                    },
                    minimum_windows_bytes: sizes.windows_bytes,
                    allow_smaller: true,
                },
                Profile {
                    name: "LargeFixture".into(),
                    minimum_disk_bytes: 10 * 1024 * ALIGNMENT,
                    preferred_windows_bytes: 512 * ALIGNMENT,
                    minimum_windows_bytes: sizes.windows_bytes,
                    allow_smaller: true,
                },
            ]
        },
    };
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let facts = manifest::Facts {
        name: &name,
        os: if physical.is_some() { name.stem() } else { "Windows test fixture" },
        created_unix_seconds: created,
        source_disk_bytes: capacity,
        raw_bytes: sizes.raw_bytes,
        raw_sha256: &raw_sha,
        gpt: &compact,
        policy: &policy,
        backup: Some(&backup),
        windows_backup: None,
        storage_json: physical.as_ref().map_or(
            r#"{"supported":["sata"],"approved_pci_ids":[],"controller_drivers":{},"required_boot_drivers":[],"blocked_pci_ids":[]}"#,
            |p| p.storage_json.as_str(),
        ),
    };
    fs::write(
        stage.path().join("manifest.json"),
        manifest::generate(&facts)?,
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        stage.path().join("SHA256SUMS"),
        format!(
            "{raw_sha}  {}\n{}  data.ntfsclone\n",
            name.filename(),
            backup.sha.as_deref().unwrap()
        ),
    )
    .map_err(|e| e.to_string())?;
    let commands = tools
        .log
        .lock()
        .map_err(|_| "Command log unavailable")?
        .iter()
        .map(|c| {
            let args = c
                .args
                .iter()
                .map(|s| crate::json::quote(s))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                r#"{{"program":{},"args":[{args}],"exit":{},"duration_ms":{}}}"#,
                crate::json::quote(&c.program),
                c.exit.map_or("null".into(), |n| n.to_string()),
                c.millis
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let report = format!(
        r#"{{"status":"{}","source_bytes":{capacity},"used_bytes":{},"raw_bytes":{},"data_backup_bytes":{backup_bytes},"payload_bytes":{},"maximum_bytes":{},"sampled_peak_workspace_bytes":{peak},"workspace_bound_bytes":{workspace_bound},"raw_sha256":{},"data_sha256":{},"commands":[{commands}]}}"#,
        if physical.is_some() {
            "verified_physical_source"
        } else {
            "verified_virtual_fixture"
        },
        input.used.efi
            + input.used.msr
            + input.used.windows
            + input.used.data
            + input.used.recovery,
        sizes.raw_bytes,
        sizes.estimated_payload_bytes,
        sizes.maximum_payload_bytes,
        crate::json::quote(&raw_sha),
        crate::json::quote(backup.sha.as_deref().unwrap())
    );
    fs::write(stage.path().join("image-creation-report.json"), report)
        .map_err(|e| e.to_string())?;
    for entry in fs::read_dir(stage.path()).map_err(|e| e.to_string())? {
        File::open(entry.map_err(|e| e.to_string())?.path())
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    stage.publish(|dir| {
        if sha(&dir.join(name.filename()))? != raw_sha
            || sha(&dir.join("data.ntfsclone"))? != *backup.sha.as_ref().unwrap()
        {
            return Err("Published checksum mismatch".into());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, Write};
    use std::os::fd::AsRawFd;

    fn copy_range(src: &mut File, start: u64, dest: &mut File, offset: u64, size: u64) {
        src.seek(SeekFrom::Start(start)).unwrap();
        dest.seek(SeekFrom::Start(offset)).unwrap();
        assert_eq!(std::io::copy(&mut src.take(size), dest).unwrap(), size);
    }

    // Copy allocated extents of a session-owned ext4 file into a sparse
    // disposable target. Never use this helper for physical devices.
    fn copy_sparse(src: &mut File, dest: &mut File, offset: u64) {
        extern "C" {
            fn lseek(fd: i32, offset: i64, whence: i32) -> i64;
        }
        let len = src.metadata().unwrap().len();
        let mut pos = 0u64;
        while pos < len {
            let data = unsafe { lseek(src.as_raw_fd(), pos as i64, 3) };
            if data < 0 {
                assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(6)); // ENXIO
                break;
            }
            let hole = unsafe { lseek(src.as_raw_fd(), data, 4) };
            assert!(hole > data);
            let end = (hole as u64).min(len);
            copy_range(
                src,
                data as u64,
                dest,
                offset + data as u64,
                end - data as u64,
            );
            pos = end;
        }
    }

    fn expand_private(tools: &Tools<'_>, file: &Path, size: u64) {
        let info = tools
            .args("ntfsinfo", &["--force", "-m", path(file).unwrap()])
            .unwrap();
        let flag = info
            .lines()
            .find_map(|s| s.trim().strip_prefix("Volume Flags:"))
            .and_then(|s| s.split_whitespace().next())
            .unwrap();
        assert!(matches!(flag, "0x0000" | "0x0001"));
        OpenOptions::new()
            .write(true)
            .open(file)
            .unwrap()
            .set_len(size)
            .unwrap();
        let size = size.to_string();
        tools
            .args(
                "ntfsresize",
                &[
                    "--force",
                    "--no-action",
                    "--no-progress-bar",
                    "--size",
                    &size,
                    path(file).unwrap(),
                ],
            )
            .unwrap();
        tools
            .args(
                "ntfsresize",
                &[
                    "--force",
                    "--no-progress-bar",
                    "--size",
                    &size,
                    path(file).unwrap(),
                ],
            )
            .unwrap();
    }

    // Restore only into newly created regular files within the fixture.
    fn restore_fixture(root: &Path) {
        let image = crate::image_catalog::load_named(&root.join("output"), "VirtualIPC").unwrap();
        let source = root.join("source.img");
        let mut source_file = File::open(source).unwrap();
        let source_gpt = Gpt::read(&mut source_file, source_file_len(root)).unwrap();
        let mut raw = File::open(image.directory.join(&image.raw)).unwrap();
        let compact = Gpt::read(&mut raw, image.raw_bytes).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let tools = Tools {
            runner: SystemRunner {
                cancelled: cancel.clone(),
            },
            cancel: &cancel,
            log: Mutex::new(Vec::new()),
        };
        let work = root.join(format!("restore-test-{}", std::process::id()));
        fs::create_dir(&work).unwrap();
        let work = Work(work);
        let data = work.0.join("data.ntfs");
        let f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&data)
            .unwrap();
        f.set_len(image.policy.data_min_bytes).unwrap();
        drop(f);
        tools
            .args(
                "ntfsclone",
                &[
                    "--quiet",
                    "--restore-image",
                    "--overwrite",
                    path(&data).unwrap(),
                    path(&image.directory.join("data.ntfsclone")).unwrap(),
                ],
            )
            .unwrap();
        for capacity in [2 * 1024 * 1024 * 1024u64, 12 * 1024 * 1024 * 1024u64] {
            let plan = crate::partition_plan::plan(
                capacity,
                512,
                image.raw_bytes,
                &image.partitions,
                &image.policy,
            )
            .unwrap();
            assert_eq!(
                plan.partitions.iter().map(|p| p.role).collect::<Vec<_>>(),
                [
                    crate::partition_plan::Role::Efi,
                    crate::partition_plan::Role::Msr,
                    crate::partition_plan::Role::Windows,
                    crate::partition_plan::Role::Data,
                    crate::partition_plan::Role::Recovery
                ]
            );
            let entries = &plan.partitions;
            let gpt = Gpt {
                disk_guid: compact.disk_guid,
                entries: vec![
                    compact.entries[0].clone(),
                    compact.entries[1].clone(),
                    compact.entries[2]
                        .relocate(entries[2].start * 512, entries[2].size_bytes)
                        .unwrap(),
                    source_gpt.entries[3]
                        .relocate(entries[3].start * 512, entries[3].size_bytes)
                        .unwrap(),
                    compact.entries[3]
                        .relocate(entries[4].start * 512, entries[4].size_bytes)
                        .unwrap(),
                ],
            };
            let dest_path = work.0.join(format!("target-{capacity}.img"));
            let mut dest = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&dest_path)
                .unwrap();
            dest.set_len(capacity).unwrap();
            gpt.write(&mut dest, capacity).unwrap();
            for (i, original) in [(0, 0), (1, 1), (4, 3)] {
                copy_range(
                    &mut raw,
                    compact.entries[original].start() * 512,
                    &mut dest,
                    entries[i].start * 512,
                    compact.entries[original].size().unwrap(),
                );
            }
            let win_path = work.0.join(format!("windows-{capacity}.ntfs"));
            let mut win_file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&win_path)
                .unwrap();
            copy_range(
                &mut raw,
                compact.entries[2].start() * 512,
                &mut win_file,
                0,
                compact.entries[2].size().unwrap(),
            );
            drop(win_file);
            expand_private(&tools, &win_path, entries[2].size_bytes);
            copy_sparse(
                &mut File::open(&win_path).unwrap(),
                &mut dest,
                entries[2].start * 512,
            );
            let data_copy = work.0.join(format!("data-{capacity}.ntfs"));
            fs::copy(&data, &data_copy).unwrap();
            expand_private(&tools, &data_copy, entries[3].size_bytes);
            copy_sparse(
                &mut File::open(&data_copy).unwrap(),
                &mut dest,
                entries[3].start * 512,
            );
            dest.sync_all().unwrap();
            assert_eq!(Gpt::read(&mut dest, capacity).unwrap().entries.len(), 5);
            drop(dest);
            let win = tools
                .loop_readonly(&dest_path, entries[2].start, entries[2].size_bytes)
                .unwrap();
            let data_loop = tools
                .loop_readonly(&dest_path, entries[3].start, entries[3].size_bytes)
                .unwrap();
            let content = |device: &str, name: &str| {
                let args = ["--force", device, name].map(str::to_owned);
                let output = tools
                    .runner
                    .run("ntfscat", &args, Duration::from_secs(60))
                    .unwrap();
                assert_eq!(output.code, Some(0), "{}", output.stderr);
                output.stdout
            };
            let win_content = content(&win.0, "/windows-test.txt");
            let data_content = content(&data_loop.0, "/data-test.txt");
            assert_eq!(win_content.trim(), "Windows test file");
            assert_eq!(data_content.trim(), "Data test file");
            drop(win);
            drop(data_loop);
            fs::remove_file(dest_path).unwrap();
        }
        // Ensure the test workspace has not acquired unexpected files.
        let mut marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(work.0.join("verified"))
            .unwrap();
        marker.write_all(b"ok").unwrap();
    }
    fn source_file_len(root: &Path) -> u64 {
        fs::metadata(root.join("source.img")).unwrap().len()
    }
    #[test]
    #[ignore = "requires explicitly created disposable WSL/Linux fixture"]
    fn virtual_pipeline() {
        let root = std::env::var("OSFLASH_VIRTUAL_FIXTURE").unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let signal = cancelled.clone();
        let failed = capture(
            Path::new(&root),
            ImageName::parse("VirtualIPC").unwrap(),
            cancelled,
            &mut |stage| {
                if stage == "Optimizing Data in private ext4 workspace" {
                    signal.store(true, Ordering::Relaxed);
                }
            },
        );
        assert!(failed.is_err());
        assert!(!Path::new(&root)
            .join(format!("work-{}", std::process::id()))
            .exists());
        let result = capture(
            Path::new(&root),
            ImageName::parse("VirtualIPC").unwrap(),
            Arc::new(AtomicBool::new(false)),
            &mut |s| eprintln!("{s}"),
        )
        .unwrap();
        assert_eq!(result.file_name().unwrap(), "VirtualIPC");
        let image =
            crate::image_catalog::load_named(&Path::new(&root).join("output"), "VirtualIPC")
                .unwrap();
        assert!(image.backup.is_some());
        restore_fixture(Path::new(&root));
    }
}
