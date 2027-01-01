use crate::{
    json::{self, Value},
    partition_plan::{self, DataMode, Partition, Policy, Profile},
};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Image {
    pub root: PathBuf,
    pub directory: PathBuf,
    pub os: String,
    pub arch: String,
    pub boot: String,
    pub table: String,
    pub sector: u64,
    pub raw: String,
    pub raw_bytes: u64,
    pub raw_sha: Option<String>,
    pub backup: Option<Backup>,
    pub windows_backup: Option<Backup>,
    pub partitions: Vec<Partition>,
    pub guids: Vec<String>,
    pub policy: Policy,
    pub supported: Vec<String>,
    pub approved_ids: Vec<String>,
    pub blocked_ids: Vec<String>,
    pub drivers: Vec<String>,
    pub controller_drivers: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct Backup {
    pub filename: String,
    pub bytes: u64,
    pub sha: Option<String>,
    pub minimum_partition_bytes: u64,
}

fn string(v: &Value, key: &str) -> Result<String, String> {
    v.get(key)
        .str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("missing {key}"))
}
fn number(v: &Value, key: &str) -> Result<u64, String> {
    v.get(key).u64().ok_or_else(|| format!("invalid {key}"))
}
fn strings(v: &Value, key: &str) -> Result<Vec<String>, String> {
    v.get(key)
        .array()
        .ok_or_else(|| format!("missing {key}"))?
        .iter()
        .map(|x| {
            x.str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("invalid {key}"))
        })
        .collect()
}
fn checksum(v: &Value) -> Result<Option<String>, String> {
    match v.get("sha256") {
        Value::Null => Ok(None),
        Value::String(s) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(s.to_ascii_lowercase()))
        }
        _ => Err("invalid SHA-256".into()),
    }
}
fn filename(s: String) -> Result<String, String> {
    if Path::new(&s).file_name().and_then(|n| n.to_str()) != Some(s.as_str())
        || s == "."
        || s == ".."
        || s.contains('\\')
    {
        return Err("manifest filenames must be simple basenames".into());
    }
    Ok(s)
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("OSFLASH_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/mnt/usb-data"))
}

pub fn load(root: &Path) -> Result<Image, String> {
    load_named(root, "Windows11IoTEnterpriseLTSC")
}

pub fn load_named(root: &Path, name: &str) -> Result<Image, String> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Err("invalid image directory name".into());
    }
    let root = root
        .canonicalize()
        .map_err(|e| format!("DATA directory: {e}"))?;
    let directory = root
        .join("OSImages")
        .join(name)
        .canonicalize()
        .map_err(|e| format!("image directory: {e}"))?;
    if !directory.starts_with(&root) {
        return Err("image directory escapes DATA".into());
    }
    let manifest = directory
        .join("manifest.json")
        .canonicalize()
        .map_err(|e| format!("manifest: {e}"))?;
    if !manifest.starts_with(&directory) || !manifest.is_file() {
        return Err("unsafe manifest path".into());
    }
    let text = std::fs::read_to_string(manifest).map_err(|e| e.to_string())?;
    let v = json::parse(&text)?;
    let version = number(&v, "schema_version")?;
    if !matches!(version, 1..=3) {
        return Err("unsupported manifest schema".into());
    }
    let raw = v.get("image");
    let backup_value = v.get("data_backup");
    if string(raw, "format")? != "RAW"
        || string(&v, "partition_table")? != "GPT"
        || string(&v, "boot_mode")? != "UEFI"
        || string(&v, "architecture")? != "x86_64"
        || number(&v, "logical_sector_size")? != 512
    {
        return Err("unsupported image profile".into());
    }
    let mut partitions = Vec::new();
    let mut guids = Vec::new();
    for p in v.get("partitions").array().ok_or("missing partitions")? {
        partitions.push(Partition {
            name: string(p, "name")?,
            start: number(p, "start")?,
            end: number(p, "end")?,
            type_guid: string(p, "type_guid")?.to_ascii_uppercase(),
            unique_guid: p.get("unique_guid").str().map(str::to_ascii_uppercase),
            gpt_name: None,
            attributes: match p.get("attributes") {
                Value::Null => None,
                v => Some(v.u64().ok_or("invalid partition attributes")?),
            },
        });
        guids.push(string(p, "type_guid")?.to_ascii_uppercase());
    }
    if partitions.len() != 4
        || partitions
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            != ["EFI", "MSR", "Windows C", "Recovery"]
    {
        return Err("expected EFI, MSR, Windows C, Recovery layout".into());
    }
    if guids.iter().any(|g| {
        g.len() != 36
            || !g.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    }) {
        return Err("invalid partition type GUID".into());
    }
    let policy = v.get("planning");
    match policy.get("partition_policy") {
        Value::Null => (),
        Value::String(s) if s == "EFI_MSR_WINDOWS_DATA_RECOVERY" || s == "PRESERVE_WINDOWS_GPT" => {
        }
        _ => return Err("unsupported partition policy".into()),
    }
    let recovery_bytes = partitions[3]
        .end
        .checked_sub(partitions[3].start)
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_mul(512))
        .ok_or("recovery size overflow")?;
    let source_windows_bytes = partitions[2]
        .end
        .checked_sub(partitions[2].start)
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_mul(512))
        .ok_or("Windows size overflow")?;
    let storage = v.get("storage");
    let (data_mode, profiles, alignment_bytes, data_min_bytes, data_label) = if version == 1 {
        (
            DataMode::RestoreBackup,
            vec![Profile {
                name: "V1".into(),
                minimum_disk_bytes: 0,
                preferred_windows_bytes: number(policy, "preferred_windows_bytes")?,
                minimum_windows_bytes: number(policy, "minimum_windows_bytes")?,
                allow_smaller: policy
                    .get("allow_smaller")
                    .bool()
                    .ok_or("invalid allow_smaller")?,
            }],
            number(policy, "alignment_bytes")?,
            number(backup_value, "minimum_partition_bytes")?,
            "Data".into(),
        )
    } else {
        let data = policy.get("data");
        let mode = match string(data, "mode")?.as_str() {
            "RESTORE_BACKUP" => DataMode::RestoreBackup,
            "CREATE_EMPTY" => DataMode::CreateEmpty,
            _ => return Err("unsupported Data provisioning mode".into()),
        };
        if string(data, "filesystem")? != "NTFS" {
            return Err("unsupported Data filesystem".into());
        }
        let label = string(data, "label")?;
        let minimum = number(data, "minimum_partition_bytes")?;
        let profiles = policy
            .get("allocation_profiles")
            .array()
            .ok_or("missing allocation profiles")?
            .iter()
            .map(|f| {
                Ok(Profile {
                    name: string(f, "name")?,
                    minimum_disk_bytes: number(f, "minimum_disk_bytes")?,
                    preferred_windows_bytes: number(f, "preferred_windows_bytes")?,
                    minimum_windows_bytes: number(f, "minimum_windows_bytes")?,
                    allow_smaller: f
                        .get("allow_smaller")
                        .bool()
                        .ok_or("invalid allow_smaller")?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        (
            mode,
            profiles,
            number(policy, "alignment_bytes")?,
            minimum,
            label,
        )
    };
    let windows_backup = match v.get("windows_backup") {
        Value::Null => None,
        w if version == 3 && string(w, "format")? == "NTFSCLONE" => {
            let b = Backup {
                filename: filename(string(w, "filename")?)?,
                bytes: number(w, "size_bytes")?,
                sha: checksum(w)?,
                minimum_partition_bytes: number(w, "minimum_partition_bytes")?,
            };
            if b.bytes == 0
                || b.minimum_partition_bytes == 0
                || b.sha.is_none()
                || !b.minimum_partition_bytes.is_multiple_of(1048576)
            {
                return Err("invalid Windows backup".into());
            }
            Some(b)
        }
        _ => return Err("unsupported Windows backup".into()),
    };
    if version == 3 && windows_backup.is_none() {
        return Err("Schema 3 requires a Windows NTFSCLONE backup".into());
    }
    let backup = if data_mode == DataMode::RestoreBackup {
        if string(backup_value, "format")? != "NTFSCLONE" {
            return Err("unsupported backup format".into());
        }
        let b = Backup {
            filename: filename(string(backup_value, "filename")?)?,
            bytes: number(backup_value, "size_bytes")?,
            sha: checksum(backup_value)?,
            minimum_partition_bytes: number(backup_value, "minimum_partition_bytes")?,
        };
        if b.bytes == 0
            || b.minimum_partition_bytes == 0
            || data_min_bytes < b.minimum_partition_bytes
        {
            return Err("Data minimum must cover the complete backup filesystem".into());
        }
        Some(b)
    } else {
        None
    };
    let policy = Policy {
        schema_version: version,
        windows_start: partitions[2].start,
        source_windows_bytes,
        recovery_bytes,
        data_min_bytes,
        alignment_bytes,
        profiles,
        data_mode,
        data_label,
    };
    if let Some(win) = &windows_backup {
        if policy
            .profiles
            .iter()
            .any(|p| p.minimum_windows_bytes < win.minimum_partition_bytes)
            || policy.source_windows_bytes != 1048576
        {
            return Err(
                "Windows clone requires a 1 MiB placeholder and sufficient allocation profiles"
                    .into(),
            );
        }
    }
    partition_plan::validate_policy(&policy, 512)?;
    let raw_bytes = number(raw, "size_bytes")?;
    if !raw_bytes.is_multiple_of(512) {
        return Err("invalid RAW size".into());
    }
    partition_plan::validate_bounds(&partitions, raw_bytes / 512, 512)?;
    let approved_ids = strings(storage, "approved_pci_ids")?;
    let mut controller_drivers = std::collections::BTreeMap::new();
    for id in &approved_ids {
        let key = id.to_ascii_uppercase();
        controller_drivers.insert(
            key.clone(),
            strings(storage.get("controller_drivers"), &key)?,
        );
    }
    Ok(Image {
        root,
        directory,
        os: string(&v, "os")?,
        arch: string(&v, "architecture")?,
        boot: string(&v, "boot_mode")?,
        table: string(&v, "partition_table")?,
        sector: 512,
        raw: filename(string(raw, "filename")?)?,
        raw_bytes,
        raw_sha: checksum(raw)?,
        backup,
        windows_backup,
        policy,
        partitions,
        guids,
        supported: strings(storage, "supported")?,
        approved_ids,
        blocked_ids: strings(storage, "blocked_pci_ids")?,
        drivers: strings(storage, "required_boot_drivers")?,
        controller_drivers,
    })
}

/// List complete, readable manifests only. Staging directories start with a dot.
pub fn list(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join("OSImages")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && load_named(root, name).is_ok())
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names
}

/// Display the RAW image filename without its extension. Keep directory names
/// separate because they identify the manifest used for validation.
pub fn display_name(root: &Path, directory: &str) -> Result<String, String> {
    let image = load_named(root, directory)?;
    Path::new(&image.raw)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "invalid image filename".into())
}

pub fn checked_file(image: &Image, name: &str, size: u64) -> Result<PathBuf, String> {
    let path = image
        .directory
        .join(name)
        .canonicalize()
        .map_err(|e| format!("{name}: {e}"))?;
    if !path.starts_with(&image.directory) {
        return Err(format!("{name} escapes image directory"));
    }
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() != size {
        return Err(format!(
            "{name}: expected {size} bytes, found {}",
            meta.len()
        ));
    }
    std::fs::File::open(&path).map_err(|e| format!("{name} unreadable: {e}"))?;
    Ok(path)
}
