//! Direct capture writes NTFSCLONE streams and a small GPT carrier to DATA.
use super::{assemble, gpt::Gpt, manifest, staging::Staging, ImageName, ALIGNMENT};
use crate::{
    command_runner::{checked, SystemRunner},
    disk,
    image_catalog::{self, Backup},
    partition_plan::{DataMode, Policy, Profile},
    validation, workspace,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

struct Source {
    disk: disk::Disk,
    parts: Vec<String>,
    sizes: Vec<u64>,
    data: PathBuf,
    storage: String,
}

fn aligned(n: u64) -> Result<u64, String> {
    n.checked_add(ALIGNMENT - 1)
        .map(|v| v / ALIGNMENT * ALIGNMENT)
        .ok_or_else(|| "Size overflow".into())
}

fn inspect(selected: &disk::Disk, runner: &SystemRunner) -> Result<Source, String> {
    let nodes = disk::topology(runner)?;
    let source = disk::verify_identity(runner, &nodes, selected)?;
    if !validation::discover()?.iter().any(|d| d == &source) {
        return Err("Source is no longer eligible".into());
    }
    disk::active_use(runner, &nodes, &source)?;
    if source.logical != 512 {
        return Err("512-byte sectors required".into());
    }
    let mut file = File::open(&source.path).map_err(|e| e.to_string())?;
    if !file
        .metadata()
        .map_err(|e| e.to_string())?
        .file_type()
        .is_block_device()
    {
        return Err("Source is not a block device".into());
    }
    let gpt = Gpt::read(&mut file, source.bytes)?;
    let types: Vec<_> = gpt.entries.iter().map(|e| e.type_bytes()).collect();
    if types
        != [
            assemble::EFI,
            assemble::MSR,
            assemble::BASIC,
            assemble::BASIC,
            assemble::RECOVERY,
        ]
    {
        return Err("Direct capture requires EFI, MSR, Windows, Data and Recovery".into());
    }
    let sizes = gpt
        .entries
        .iter()
        .map(|e| e.size())
        .collect::<Result<Vec<_>, _>>()?;
    if [sizes[0], sizes[1], sizes[4]]
        .iter()
        .any(|n| !n.is_multiple_of(ALIGNMENT))
    {
        return Err("System partitions must be MiB aligned".into());
    }
    let mut parts = Vec::new();
    for entry in &gpt.entries {
        let mut found = None;
        for node in nodes
            .values()
            .filter(|n| n.parents.contains(&source.path) && n.disk.kind == "part")
        {
            let start = checked(
                runner,
                "lsblk",
                &["--noheadings", "--output", "START", &node.disk.path],
                30,
            )?
            .trim()
            .parse::<u64>()
            .map_err(|_| "Invalid partition start")?;
            if start == entry.start() && node.disk.bytes == entry.size()? {
                if found.is_some() {
                    return Err("Ambiguous partition".into());
                }
                found = Some(node);
            }
        }
        parts.push(found.ok_or("Partition topology differs from GPT")?);
    }
    if !parts[0].fs.eq_ignore_ascii_case("vfat") {
        return Err("EFI must be FAT".into());
    }
    let mut used = Vec::new();
    for i in [2, 3] {
        if !parts[i].fs.eq_ignore_ascii_case("ntfs") {
            return Err("Windows and Data must be unencrypted NTFS".into());
        }
        let info = checked(runner, "ntfsinfo", &["-m", &parts[i].disk.path], 60)?;
        let field = |key: &str| {
            info.lines()
                .find_map(|s| s.trim().strip_prefix(key))
                .and_then(|s| s.split_whitespace().next())
                .ok_or_else(|| format!("Missing {key}"))
        };
        if field("Volume Flags:")? != "0x0000" {
            return Err(format!(
                "{} must be clean before capture",
                parts[i].disk.path
            ));
        }
        let num = |key: &str| -> Result<u64, String> {
            field(key)?.parse().map_err(|_| format!("Invalid {key}"))
        };
        let total = num("Volume Size in Clusters:")?;
        let free = num("Free Clusters:")?;
        let cluster = num("Cluster Size:")?;
        let bytes = total
            .checked_sub(free)
            .and_then(|n| n.checked_mul(cluster))
            .ok_or("Invalid NTFS geometry")?;
        if cluster == 0 || bytes > sizes[i] {
            return Err("Invalid NTFS geometry".into());
        }
        used.push(bytes);
    }
    let listing = checked(
        runner,
        "ntfsls",
        &["-a", "-p", "/", &parts[2].disk.path],
        60,
    )?;
    if listing
        .lines()
        .any(|s| s.trim().eq_ignore_ascii_case("hiberfil.sys"))
    {
        return Err("Disable Windows hibernation and fully shut down".into());
    }
    if !parts[4].fs.eq_ignore_ascii_case("ntfs") {
        return Err("Recovery must be NTFS".into());
    }
    let data = image_catalog::data_dir()
        .canonicalize()
        .map_err(|e| format!("DATA: {e}"))?;
    let path = data.to_str().ok_or("Invalid DATA path")?;
    let mount = checked(
        runner,
        "findmnt",
        &[
            "--json",
            "--mountpoint",
            path,
            "--output",
            "SOURCE,TARGET,OPTIONS",
        ],
        30,
    )?;
    let mount = crate::json::parse(&mount)?;
    let fs = mount
        .get("filesystems")
        .array()
        .and_then(|a| a.first())
        .ok_or("DATA is not mounted")?;
    if fs.get("target").str() != Some(path)
        || !fs
            .get("options")
            .str()
            .is_some_and(|o| workspace::option_present(o, "rw"))
    {
        return Err("DATA must be a writable mountpoint".into());
    }
    workspace::check_capture_backing(runner, &nodes, &data, &data)?;
    let policy_path = std::env::var_os("OSFLASH_STORAGE_POLICY")
        .ok_or("Set OSFLASH_STORAGE_POLICY to an approved storage policy JSON")?;
    let storage = fs::read_to_string(policy_path).map_err(|e| format!("Storage policy: {e}"))?;
    let policy = crate::json::parse(&storage)?;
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
    let free = checked(runner, "df", &["-B1", "--output=avail", path], 30)?
        .lines()
        .find_map(|s| s.trim().parse::<u64>().ok())
        .ok_or("Cannot read DATA free space")?;
    // Conservative clone overhead plus all system partition bytes and reserve.
    let required = used
        .iter()
        .try_fold(256 * ALIGNMENT, |n, v| {
            n.checked_add(*v)?
                .checked_add(*v / 32)?
                .checked_add(16 * ALIGNMENT)
        })
        .and_then(|n| n.checked_add(sizes[0]))
        .and_then(|n| n.checked_add(sizes[1]))
        .and_then(|n| n.checked_add(sizes[4]))
        .and_then(|n| n.checked_add(4 * ALIGNMENT))
        .ok_or("Storage estimate overflow")?;
    if free < required {
        return Err(format!(
            "DATA needs {:.2} GiB free; {:.2} GiB available",
            required as f64 / 1073741824.0,
            free as f64 / 1073741824.0
        ));
    }
    Ok(Source {
        disk: source,
        parts: parts.iter().map(|n| n.disk.path.clone()).collect(),
        sizes,
        data,
        storage,
    })
}

pub fn preview(selected: &disk::Disk, cancel: Arc<AtomicBool>) -> Result<Vec<String>, String> {
    let runner = SystemRunner { cancelled: cancel };
    let s = inspect(selected, &runner)?;
    Ok(vec![
        format!("Source: {} | read-only", s.disk.path),
        format!("Windows: {} bytes, preserved size", s.sizes[2]),
        format!("Data: {} bytes, preserved size", s.sizes[3]),
        format!("Destination: {}", s.data.display()),
        "Direct NTFSCLONE capture; no workspace required.".into(),
        "Target must accommodate original Windows and Data sizes.".into(),
    ])
}

fn hash(path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

fn clone_volume(
    r: &SystemRunner,
    dev: &str,
    dest: &Path,
    minimum: u64,
    cancel: &AtomicBool,
) -> Result<Backup, String> {
    let dest_str = dest.to_str().ok_or("Invalid output path")?;
    checked(
        r,
        "ntfsclone",
        &["--quiet", "--save-image", "--output", dest_str, dev],
        86400,
    )?;
    checked(
        r,
        "ntfsclone",
        &["--restore-image", "--no-action", dest_str],
        86400,
    )?;
    Ok(Backup {
        filename: dest
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("Invalid filename")?
            .into(),
        bytes: fs::metadata(dest).map_err(|e| e.to_string())?.len(),
        sha: Some(hash(dest, cancel)?),
        minimum_partition_bytes: aligned(minimum)?,
    })
}

pub fn capture(
    selected: &disk::Disk,
    name: ImageName,
    cancel: Arc<AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let runner = SystemRunner {
        cancelled: cancel.clone(),
    };
    progress("Checking source and DATA...");
    let s = inspect(selected, &runner)?;
    let catalog = s.data.join("OSImages");
    match fs::create_dir(&catalog) {
        Ok(()) => {}
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&catalog)
                    .map_err(|e| e.to_string())?
                    .file_type()
                    .is_dir() => {}
        Err(e) => return Err(e.to_string()),
    }
    let stage = Staging::create(&catalog, name.clone())?;
    progress("Saving Windows NTFSCLONE to DATA...");
    let windows = clone_volume(
        &runner,
        &s.parts[2],
        &stage.path().join("windows.ntfsclone"),
        s.sizes[2],
        &cancel,
    )?;
    progress("Saving Data NTFSCLONE to DATA...");
    let data = clone_volume(
        &runner,
        &s.parts[3],
        &stage.path().join("data.ntfsclone"),
        s.sizes[3],
        &cancel,
    )?;
    // Recheck identity and offline state before copying system partitions.
    let nodes = disk::topology(&runner)?;
    disk::verify_identity(&runner, &nodes, &s.disk)?;
    disk::active_use(&runner, &nodes, &s.disk)?;
    let mut source = File::open(&s.disk.path).map_err(|e| e.to_string())?;
    let original = Gpt::read(&mut source, s.disk.bytes)?;
    progress("Copying and verifying EFI, MSR and Recovery...");
    let raw_path = stage.path().join(name.filename());
    let raw_bytes = assemble::direct_carrier(&mut source, &original, &raw_path, &mut |_| {
        !cancel.load(Ordering::Relaxed)
    })?;
    let raw_sha = hash(&raw_path, &cancel)?;
    let mut raw = File::open(&raw_path).map_err(|e| e.to_string())?;
    let gpt = Gpt::read(&mut raw, raw_bytes)?;
    let policy = Policy {
        schema_version: 3,
        windows_start: gpt.entries[2].start(),
        source_windows_bytes: ALIGNMENT,
        recovery_bytes: s.sizes[4],
        data_min_bytes: data.minimum_partition_bytes,
        alignment_bytes: ALIGNMENT,
        data_mode: DataMode::RestoreBackup,
        data_label: "Data".into(),
        profiles: vec![Profile {
            name: "PreserveSourceSizes".into(),
            minimum_disk_bytes: 1,
            preferred_windows_bytes: windows.minimum_partition_bytes,
            minimum_windows_bytes: windows.minimum_partition_bytes,
            allow_smaller: false,
        }],
    };
    let facts = manifest::Facts {
        name: &name,
        os: name.stem(),
        created_unix_seconds: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        source_disk_bytes: s.disk.bytes,
        raw_bytes,
        raw_sha256: &raw_sha,
        gpt: &gpt,
        policy: &policy,
        backup: Some(&data),
        windows_backup: Some(&windows),
        storage_json: &s.storage,
    };
    fs::write(
        stage.path().join("manifest.json"),
        manifest::generate(&facts)?,
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        stage.path().join("SHA256SUMS"),
        format!(
            "{}  {}\n{}  windows.ntfsclone\n{}  data.ntfsclone\n",
            raw_sha,
            name.filename(),
            windows.sha.as_deref().unwrap_or(""),
            data.sha.as_deref().unwrap_or("")
        ),
    )
    .map_err(|e| e.to_string())?;
    fs::write(stage.path().join("image-creation-report.json"),
         r#"{"status":"verified_direct_capture","format":"NTFSCLONE","original_sizes_preserved":true}"#)
         .map_err(|e| e.to_string())?;
    for entry in fs::read_dir(stage.path()).map_err(|e| e.to_string())? {
        File::open(entry.map_err(|e| e.to_string())?.path())
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    progress("Publishing verified image...");
    stage.publish(|_| Ok(()))
}
