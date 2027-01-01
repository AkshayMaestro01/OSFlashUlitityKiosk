//! Schema 2 manifest builder. All hardware policy and filesystem minima must
//! be supplied by verified analysis; this code never infers driver support.
use super::{gpt::Gpt, ImageName};
use crate::{
    image_catalog::Backup,
    json::quote,
    partition_plan::{self, DataMode, Policy},
};

pub struct Facts<'a> {
    pub name: &'a ImageName,
    pub os: &'a str,
    pub created_unix_seconds: u64,
    pub source_disk_bytes: u64,
    pub raw_bytes: u64,
    pub raw_sha256: &'a str,
    pub gpt: &'a Gpt,
    pub policy: &'a Policy,
    pub backup: Option<&'a Backup>,
    pub windows_backup: Option<&'a Backup>,
    // Must be generated from the operator-approved storage policy.
    pub storage_json: &'a str,
}

pub fn generate(f: &Facts<'_>) -> Result<String, String> {
    partition_plan::validate_policy(f.policy, 512)?;
    let digest_ok = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !digest_ok(f.raw_sha256)
        || f.os.is_empty()
        || f.gpt.entries.len() != 4
        || (f.policy.data_mode == DataMode::RestoreBackup) != f.backup.is_some()
    {
        return Err("Incomplete manifest facts".into());
    }
    if let Some(b) = f.backup {
        if b.sha.as_deref().is_none_or(|s| !digest_ok(s))
            || b.bytes == 0
            || b.minimum_partition_bytes == 0
            || b.minimum_partition_bytes > f.policy.data_min_bytes
        {
            return Err("Invalid Data backup facts".into());
        }
    }
    let storage = crate::json::parse(f.storage_json)?;
    for key in [
        "supported",
        "approved_pci_ids",
        "required_boot_drivers",
        "blocked_pci_ids",
    ] {
        if storage.get(key).array().is_none() {
            return Err(format!("Missing storage policy {key}"));
        }
    }
    if matches!(storage.get("controller_drivers"), crate::json::Value::Null) {
        return Err("Missing controller driver policy".into());
    }
    let partitions = ["EFI", "MSR", "Windows C", "Recovery"].iter().zip(&f.gpt.entries)
        .map(|(name, e)| format!(r#"{{"name":{},"start":{},"end":{},"type_guid":{},"unique_guid":{},"attributes":{}}}"#,
            quote(name), e.start(), e.end(), quote(&e.guid(0)), quote(&e.guid(16)), e.attributes()))
        .collect::<Vec<_>>().join(",");
    let profiles = f.policy.profiles.iter().map(|p| format!(
        r#"{{"name":{},"minimum_disk_bytes":{},"preferred_windows_bytes":{},"minimum_windows_bytes":{},"allow_smaller":{}}}"#,
        quote(&p.name), p.minimum_disk_bytes, p.preferred_windows_bytes, p.minimum_windows_bytes, p.allow_smaller
    )).collect::<Vec<_>>().join(",");
    let encode_backup = |backup: Option<&Backup>| match backup {
        Some(b) => format!(
            r#"{{"filename":{},"format":"NTFSCLONE","size_bytes":{},"minimum_partition_bytes":{},"sha256":{}}}"#,
            quote(&b.filename),
            b.bytes,
            b.minimum_partition_bytes,
            quote(b.sha.as_deref().unwrap())
        ),
        None => "null".into(),
    };
    let backup = encode_backup(f.backup);
    let windows_backup = encode_backup(f.windows_backup);
    Ok(format!(
        r#"{{
      "schema_version":{},"os":{},"architecture":"x86_64","boot_mode":"UEFI",
      "partition_table":"GPT","logical_sector_size":512,
      "image":{{"filename":{},"format":"RAW","size_bytes":{},"sha256":{}}},
      "partitions":[{}],
      "planning":{{"alignment_bytes":1048576,"partition_policy":"EFI_MSR_WINDOWS_DATA_RECOVERY",
        "allocation_profiles":[{}],"data":{{"mode":{},"filesystem":"NTFS","label":{},"minimum_partition_bytes":{}}}}},
      "storage":{},"data_backup":{},"windows_backup":{},
      "creation":{{"created_unix_seconds":{},"source_disk_bytes":{},"tool_version":{}}}
    }}"#,
        if f.windows_backup.is_some() { 3 } else { 2 },
        quote(f.os),
        quote(&f.name.filename()),
        f.raw_bytes,
        quote(f.raw_sha256),
        partitions,
        profiles,
        quote(f.policy.data_mode.name()),
        quote(&f.policy.data_label),
        f.policy.data_min_bytes,
        f.storage_json,
        backup,
        windows_backup,
        f.created_unix_seconds,
        f.source_disk_bytes,
        quote(env!("CARGO_PKG_VERSION"))
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{image_creation::ALIGNMENT as M, partition_plan::Profile};

    #[test]
    fn generated_manifest_is_accepted_by_catalog() {
        let name = ImageName::parse("ManifestTest").unwrap();
        let gpt = Gpt::fixture(&[[1; 16], [2; 16], [3; 16], [4; 16]], &[M, M, 2 * M, M]);
        let policy = Policy {
            schema_version: 2,
            windows_start: gpt.entries[2].start(),
            source_windows_bytes: 2 * M,
            recovery_bytes: M,
            data_min_bytes: M,
            alignment_bytes: M,
            data_mode: DataMode::CreateEmpty,
            data_label: "Data".into(),
            profiles: vec![Profile {
                name: "Default".into(),
                minimum_disk_bytes: 32 * M,
                preferred_windows_bytes: 2 * M,
                minimum_windows_bytes: 2 * M,
                allow_smaller: false,
            }],
        };
        let facts = Facts {
            name: &name,
            os: "Windows (edition unverified)",
            created_unix_seconds: 0,
            source_disk_bytes: 16 * M,
            raw_bytes: 16 * M,
            raw_sha256: &"a".repeat(64),
            gpt: &gpt,
            policy: &policy,
            backup: None,
            windows_backup: None,
            storage_json: r#"{"supported":["sata"],"approved_pci_ids":[],"controller_drivers":{},"required_boot_drivers":[],"blocked_pci_ids":[]}"#,
        };
        let manifest = generate(&facts).unwrap();
        let root =
            std::env::temp_dir().join(format!("osflash-manifest-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let dir = root.join("OSImages").join(name.stem());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        let image = crate::image_catalog::load_named(&root, name.stem()).unwrap();
        assert_eq!(image.raw, "ManifestTest.img");
        assert_eq!(crate::image_catalog::list(&root), vec!["ManifestTest"]);
        assert!(ImageName::parse("manifesttest")
            .unwrap()
            .check_available(&root.join("OSImages"))
            .is_err());
        let carrier = Gpt::fixture(&[[1; 16], [2; 16], [3; 16], [4; 16]], &[M, M, M, M]);
        let direct_policy = Policy {
            windows_start: carrier.entries[2].start(),
            source_windows_bytes: M,
            schema_version: 3,
            ..policy.clone()
        };
        let windows = Backup {
            filename: "windows.ntfsclone".into(),
            bytes: M,
            sha: Some("b".repeat(64)),
            minimum_partition_bytes: 2 * M,
        };
        let direct = Facts {
            gpt: &carrier,
            policy: &direct_policy,
            windows_backup: Some(&windows),
            ..facts
        };
        std::fs::write(dir.join("manifest.json"), generate(&direct).unwrap()).unwrap();
        let image = crate::image_catalog::load_named(&root, name.stem()).unwrap();
        assert_eq!(image.windows_backup.unwrap().minimum_partition_bytes, 2 * M);
        std::fs::remove_dir_all(root).unwrap();
    }
}
