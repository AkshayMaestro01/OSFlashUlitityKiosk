use crate::{
    command_runner::{checked, Runner},
    disk, json,
};
use std::path::{Path, PathBuf};

pub fn readonly_boot() -> bool {
    std::env::var_os("OSFLASH_READONLY_BOOT").as_deref() == Some(std::ffi::OsStr::new("1"))
}

/// Capture may write to separate storage while the boot medium stays protected.
pub fn check_capture_backing(
    r: &dyn Runner,
    nodes: &disk::Topology,
    data: &Path,
    work: &Path,
) -> Result<(), String> {
    if !readonly_boot() {
        return Ok(());
    }
    let boot = disk::protected(r, nodes, &[Path::new("/")])?;
    let destinations = disk::protected(r, nodes, &[data, work])?;
    if boot.is_empty() || destinations.is_empty() || !boot.is_disjoint(&destinations) {
        return Err(
            "Capture output and workspace must be on storage separate from the protected boot disk"
                .into(),
        );
    }
    Ok(())
}

fn mount_info(
    r: &dyn Runner,
    path: &Path,
    exact: bool,
) -> Result<(String, String, String), String> {
    let path = path.to_str().ok_or("non-UTF8 workspace path")?;
    let out = checked(
        r,
        "findmnt",
        &[
            "--json",
            if exact { "--mountpoint" } else { "--target" },
            path,
            "--output",
            "TARGET,FSTYPE,OPTIONS",
        ],
        30,
    )?;
    let value = json::parse(&out)?;
    let fs = value
        .get("filesystems")
        .array()
        .and_then(|a| a.first())
        .ok_or("missing mount information")?;
    let field = |name| {
        fs.get(name)
            .str()
            .map(str::to_owned)
            .ok_or_else(|| format!("missing mount {name}"))
    };
    Ok((field("target")?, field("fstype")?, field("options")?))
}

pub fn option_present(options: &str, option: &str) -> bool {
    options.split(',').any(|v| v == option)
}

pub fn swaps_inactive(text: &str) -> bool {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    lines.next().is_some_and(|l| l.starts_with("Filename")) && lines.next().is_none()
}

pub fn report_root(data: &Path, r: &dyn Runner) -> Result<PathBuf, String> {
    if !readonly_boot() {
        return Ok(data.to_owned());
    }
    let data = data.canonicalize().map_err(|e| format!("DATA: {e}"))?;
    let (mount, _, options) = mount_info(r, &data, true)?;
    if Path::new(&mount) != data || !option_present(&options, "ro") {
        return Err("read-only boot mode requires DATA mounted read-only".into());
    }
    let nodes = disk::topology(r)?;
    let backing = disk::protected(r, &nodes, &[&data, Path::new("/")])?;
    if backing.is_empty() || backing.iter().any(|p| !nodes[p].disk.readonly) {
        return Err("DATA backing disk must be read-only at block-device level".into());
    }
    let swaps = std::fs::read_to_string("/proc/swaps").map_err(|e| e.to_string())?;
    if !swaps_inactive(&swaps) {
        return Err("read-only boot mode requires no active swap".into());
    }
    let path = std::env::var_os("OSFLASH_WORK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/os-flash-work"));
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("RAM workspace unavailable: {e}"))?;
    if path != canonical || canonical.starts_with(&data) || !canonical.is_dir() {
        return Err("RAM workspace must be a canonical directory outside DATA".into());
    }
    let (_, fs_type, options) = mount_info(r, &canonical, false)?;
    if fs_type != "tmpfs" || !option_present(&options, "rw") {
        return Err("workspace must be on writable tmpfs".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&canonical).map_err(|e| e.to_string())?;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err("RAM workspace must be root-owned and not group/world writable".into());
        }
    }
    Ok(canonical)
}

pub fn check_memory(required: u64) -> Result<(), String> {
    if !readonly_boot() {
        return Ok(());
    }
    let info = std::fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?;
    let available = info
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|n| n.checked_mul(1024))
        .ok_or("MemAvailable unavailable")?;
    let minimum = required
        .checked_add(256 * 1024 * 1024)
        .ok_or("memory requirement overflow")?;
    if available < minimum {
        return Err(format!(
            "insufficient RAM: {available} bytes available, {minimum} required"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_must_be_disabled() {
        assert!(swaps_inactive("Filename Type Size Used Priority\n"));
        assert!(!swaps_inactive(
            "Filename Type Size Used Priority\n/dev/sda2 partition 100 0 -2\n"
        ));
        assert!(!swaps_inactive(""));
    }

    #[test]
    fn mount_options_are_exact() {
        assert!(option_present("ro,nosuid,nodev", "ro"));
        assert!(!option_present("rw,errors=remount-ro", "ro"));
    }
}
