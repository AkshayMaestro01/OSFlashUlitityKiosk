use std::path::Path;

mod assemble;
#[cfg(target_os = "linux")]
mod direct;
mod gpt;
mod manifest;
mod staging;
#[cfg(target_os = "linux")]
mod virtual_capture;

#[cfg(target_os = "linux")]
pub use direct::{capture as capture_direct, preview as preview_direct};

#[cfg(target_os = "linux")]
pub fn preview_disposable(
    base: &Path,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Vec<String>, String> {
    virtual_capture::preview(base, cancel)
}

#[cfg(target_os = "linux")]
pub fn disposable_source(base: &Path) -> Result<(std::path::PathBuf, u64), String> {
    virtual_capture::fixture_source(base)
}

#[cfg(target_os = "linux")]
pub fn capture_disposable(
    base: &Path,
    name: ImageName,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<std::path::PathBuf, String> {
    virtual_capture::capture(base, name, cancel, progress)
}

#[cfg(target_os = "linux")]
pub fn capture_physical(
    disk: &crate::disk::Disk,
    name: ImageName,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<std::path::PathBuf, String> {
    virtual_capture::capture_physical(disk, name, cancel, progress)
}

#[cfg(target_os = "linux")]
pub fn source_fat_used(file: &mut std::fs::File, offset: u64, bytes: u64) -> Result<u64, String> {
    virtual_capture::fat_used(file, offset, bytes)
}

#[cfg(target_os = "linux")]
pub fn read_source_gpt<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    bytes: u64,
) -> Result<Vec<(u64, u64, String)>, String> {
    let gpt = gpt::Gpt::read(source, bytes)?;
    let types: Vec<_> = gpt.entries.iter().map(|p| p.type_bytes()).collect();
    if types
        != [
            assemble::EFI,
            assemble::MSR,
            assemble::BASIC,
            assemble::RECOVERY,
        ]
        && types
            != [
                assemble::EFI,
                assemble::MSR,
                assemble::BASIC,
                assemble::BASIC,
                assemble::RECOVERY,
            ]
    {
        return Err("Unsupported GPT partition layout".into());
    }
    Ok(gpt
        .entries
        .iter()
        .map(|p| (p.start(), p.end(), p.guid(0)))
        .collect())
}

pub const ALLOWANCE: u64 = 2_147_483_648;
pub const ALIGNMENT: u64 = 1_048_576;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageName(String);

impl ImageName {
    pub fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        let stem = if input.to_ascii_lowercase().ends_with(".img") {
            &input[..input.len() - 4]
        } else {
            input
        };
        if stem.is_empty()
            || stem.starts_with('.')
            || stem.len() > 120
            || stem.ends_with([' ', '.'])
            || stem.to_ascii_lowercase().ends_with(".img")
            || stem
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
            || stem == "."
            || stem == ".."
        {
            return Err("Invalid image name".into());
        }
        let device = stem.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (device.len() == 4
                && (device.starts_with("COM") || device.starts_with("LPT"))
                && matches!(device.as_bytes()[3], b'1'..=b'9'))
        {
            return Err("Reserved image name".into());
        }
        Ok(Self(stem.to_owned()))
    }
    pub fn stem(&self) -> &str {
        &self.0
    }
    pub fn filename(&self) -> String {
        format!("{}.img", self.0)
    }
    pub fn check_available(&self, catalog: &Path) -> Result<(), String> {
        let entries = match std::fs::read_dir(catalog) {
            Ok(entries) => entries,
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && catalog.parent().is_some_and(Path::is_dir) =>
            {
                return Ok(())
            }
            Err(e) => return Err(format!("Image catalog: {e}")),
        };
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name().to_string_lossy().to_lowercase() == self.0.to_lowercase() {
                return Err("An image with this name already exists".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Usage {
    // Allocated filesystem bytes, including allocation metadata. MSR is counted in full.
    pub efi: u64,
    pub msr: u64,
    pub windows: u64,
    pub data: u64,
    pub recovery: u64,
}

#[derive(Clone, Debug)]
pub struct LayoutInput {
    pub efi_bytes: u64,
    pub msr_bytes: u64,
    pub windows_source_bytes: u64,
    // Must come from a successful read-only resize simulation.
    pub windows_min_bytes: u64,
    pub recovery_bytes: u64,
    // Conservative upper bound of the NTFSCLONE output, not its restore minimum.
    pub data_backup_bound: u64,
    pub used: Usage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SizePlan {
    pub windows_start: u64,
    pub windows_bytes: u64,
    pub recovery_start: u64,
    pub raw_bytes: u64,
    pub maximum_payload_bytes: u64,
    pub estimated_payload_bytes: u64,
}

fn add(a: u64, b: u64) -> Result<u64, String> {
    a.checked_add(b).ok_or_else(|| "Image size overflow".into())
}
fn align(n: u64) -> Result<u64, String> {
    Ok(add(n, ALIGNMENT - 1)? / ALIGNMENT * ALIGNMENT)
}
pub fn plan(input: &LayoutInput) -> Result<SizePlan, String> {
    if [
        input.efi_bytes,
        input.msr_bytes,
        input.windows_source_bytes,
        input.windows_min_bytes,
        input.recovery_bytes,
    ]
    .contains(&0)
        || [
            input.efi_bytes,
            input.msr_bytes,
            input.windows_source_bytes,
            input.recovery_bytes,
        ]
        .iter()
        .any(|n| n % 512 != 0)
        || input.windows_min_bytes > input.windows_source_bytes
        || [input.efi_bytes, input.msr_bytes, input.recovery_bytes]
            .iter()
            .any(|n| !n.is_multiple_of(ALIGNMENT))
        || input.used.windows > input.windows_source_bytes
        || input.used.efi > input.efi_bytes
        || input.used.msr > input.msr_bytes
        || input.used.recovery > input.recovery_bytes
    {
        return Err("Invalid filesystem sizes".into());
    }
    let used = [
        &input.used.efi,
        &input.used.msr,
        &input.used.windows,
        &input.used.data,
        &input.used.recovery,
    ]
    .into_iter()
    .try_fold(0u64, |sum, n| add(sum, *n))?;
    let maximum_payload_bytes = add(used, ALLOWANCE)?;
    // Reserve the protective MBR and primary GPT, then align each partition.
    let efi_start = ALIGNMENT;
    let msr_start = align(add(efi_start, input.efi_bytes)?)?;
    let windows_start = align(add(msr_start, input.msr_bytes)?)?;
    let windows_bytes = align(input.windows_min_bytes.max(input.used.windows))?;
    if windows_bytes > input.windows_source_bytes {
        return Err("Aligned Windows minimum exceeds source partition".into());
    }
    let recovery_start = align(add(windows_start, windows_bytes)?)?;
    // Backup GPT entries and header occupy the last 33 sectors.
    let raw_bytes = align(add(add(recovery_start, input.recovery_bytes)?, 33 * 512)?)?;
    let estimated_payload_bytes = add(raw_bytes, input.data_backup_bound)?;
    if estimated_payload_bytes > maximum_payload_bytes {
        return Err(format!("Minimum estimated payload {estimated_payload_bytes} bytes exceeds budget {maximum_payload_bytes} bytes"));
    }
    Ok(SizePlan {
        windows_start,
        windows_bytes,
        recovery_start,
        raw_bytes,
        maximum_payload_bytes,
        estimated_payload_bytes,
    })
}

pub fn check_storage(
    available: u64,
    final_payload: u64,
    temporary_peak: u64,
    reserve: u64,
) -> Result<(), String> {
    let required = add(add(final_payload, temporary_peak)?, reserve)?;
    if available < required {
        return Err(format!(
            "Insufficient destination storage: {required} bytes required, {available} available"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(
            ImageName::parse(" IPC_V1.IMG ").unwrap().filename(),
            "IPC_V1.img"
        );
        for n in [
            "",
            "../x",
            "a/b",
            "a\\b",
            "CON.txt",
            "LPT1",
            "x.img.img",
            "bad:",
            "..",
        ] {
            assert!(ImageName::parse(n).is_err(), "{n}");
        }
    }
    fn fixture() -> LayoutInput {
        LayoutInput {
            efi_bytes: 256 * ALIGNMENT,
            msr_bytes: 16 * ALIGNMENT,
            windows_source_bytes: 100 * 1024 * ALIGNMENT,
            windows_min_bytes: 20 * 1024 * ALIGNMENT,
            recovery_bytes: 1024 * ALIGNMENT,
            data_backup_bound: 1024 * ALIGNMENT,
            used: Usage {
                efi: 100 * ALIGNMENT,
                msr: 16 * ALIGNMENT,
                windows: 20 * 1024 * ALIGNMENT,
                data: 1024 * ALIGNMENT,
                recovery: 800 * ALIGNMENT,
            },
        }
    }
    #[test]
    fn budget_and_alignment() {
        let p = plan(&fixture()).unwrap();
        assert_eq!(
            p.maximum_payload_bytes,
            (100 + 16 + 20 * 1024 + 1024 + 800) * ALIGNMENT + ALLOWANCE
        );
        assert_eq!(p.raw_bytes % ALIGNMENT, 0);
        let mut i = fixture();
        i.data_backup_bound = u64::MAX;
        assert!(plan(&i).is_err());
        let mut i = fixture();
        i.data_backup_bound += ALLOWANCE * 2;
        assert!(plan(&i).is_err());
    }
    #[test]
    fn storage_is_simultaneous_and_checked() {
        assert!(check_storage(100, 60, 30, 10).is_ok());
        assert!(check_storage(99, 60, 30, 10).is_err());
        assert!(check_storage(u64::MAX, u64::MAX, 1, 0).is_err());
    }
}
