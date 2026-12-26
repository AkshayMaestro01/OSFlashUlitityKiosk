use crate::{
    json::{self, Value},
    partition_plan::{Partition, Policy},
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
    pub backup: String,
    pub backup_bytes: u64,
    pub backup_sha: Option<String>,
    pub partitions: Vec<Partition>,
    pub guids: Vec<String>,
    pub policy: Policy,
    pub supported: Vec<String>,
    pub approved_ids: Vec<String>,
    pub blocked_ids: Vec<String>,
    pub drivers: Vec<String>,
    pub controller_drivers: std::collections::BTreeMap<String, Vec<String>>,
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
    let root = root
        .canonicalize()
        .map_err(|e| format!("DATA directory: {e}"))?;
    let directory = root
        .join("OSImages/Windows11IoTEnterpriseLTSC")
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
    if number(&v, "schema_version")? != 1 {
        return Err("unsupported manifest schema".into());
    }
    let raw = v.get("image");
    let backup = v.get("data_backup");
    if string(raw, "format")? != "RAW"
        || string(backup, "format")? != "NTFSCLONE"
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
            attributes: p.get("attributes").u64(),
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
    let policy = v.get("planning");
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
        raw_bytes: number(raw, "size_bytes")?,
        raw_sha: checksum(raw)?,
        backup: filename(string(backup, "filename")?)?,
        backup_bytes: number(backup, "size_bytes")?,
        backup_sha: checksum(backup)?,
        policy: Policy {
            windows_start: partitions[2].start,
            source_windows_bytes,
            recovery_bytes,
            data_min_bytes: number(backup, "minimum_partition_bytes")?,
            preferred_windows_bytes: number(policy, "preferred_windows_bytes")?,
            minimum_windows_bytes: number(policy, "minimum_windows_bytes")?,
            alignment_bytes: number(policy, "alignment_bytes")?,
            allow_smaller: policy
                .get("allow_smaller")
                .bool()
                .ok_or("invalid allow_smaller")?,
        },
        partitions,
        guids,
        supported: strings(storage, "supported")?,
        approved_ids,
        blocked_ids: strings(storage, "blocked_pci_ids")?,
        drivers: strings(storage, "required_boot_drivers")?,
        controller_drivers,
    })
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
