#[derive(Clone, Debug, PartialEq)]
pub struct Partition {
    pub name: String,
    pub start: u64,
    pub end: u64,
    pub type_guid: String,
    pub attributes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataMode {
    RestoreBackup,
    CreateEmpty,
    None,
}
impl DataMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::RestoreBackup => "RESTORE_BACKUP",
            Self::CreateEmpty => "CREATE_EMPTY",
            Self::None => "NONE",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub minimum_disk_bytes: u64,
    pub preferred_windows_bytes: u64,
    pub minimum_windows_bytes: u64,
    pub allow_smaller: bool,
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub schema_version: u64,
    pub windows_start: u64,
    pub source_windows_bytes: u64,
    pub recovery_bytes: u64,
    pub data_min_bytes: u64,
    pub alignment_bytes: u64,
    pub profiles: Vec<Profile>,
    pub data_mode: DataMode,
    pub data_label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlannedPartition {
    pub number: usize,
    pub name: String,
    pub start: u64,
    pub end: u64,
    pub size_bytes: u64,
    pub type_guid: String,
    pub attributes: Option<u64>,
    pub filesystem: String,
    pub operation: String,
}

#[derive(Clone, Debug)]
pub struct PartitionPlan {
    pub schema_version: u64,
    pub selected_profile: String,
    pub data_mode: DataMode,
    pub data_label: Option<String>,
    pub target_capacity_bytes: u64,
    pub logical_sector_size: u64,
    pub alignment_bytes: u64,
    pub preferred_windows_bytes: u64,
    pub minimum_windows_bytes: u64,
    pub planned_windows_bytes: u64,
    pub planned_data_bytes: u64,
    pub minimum_data_bytes: u64,
    pub preferred_reduced: bool,
    pub reason: String,
    pub partitions: Vec<PlannedPartition>,
}
impl std::ops::Deref for PartitionPlan {
    type Target = [PlannedPartition];
    fn deref(&self) -> &Self::Target {
        &self.partitions
    }
}

impl PartitionPlan {
    pub fn valid(&self) -> bool {
        let n = if self.data_mode == DataMode::None {
            4
        } else {
            5
        };
        if self.partitions.len() != n
            || self.logical_sector_size != 512
            || self.alignment_bytes < self.logical_sector_size
            || !self.alignment_bytes.is_power_of_two()
            || !self
                .target_capacity_bytes
                .is_multiple_of(self.logical_sector_size)
            || self.planned_windows_bytes < self.minimum_windows_bytes
            || self.planned_data_bytes < self.minimum_data_bytes
            || (self.data_mode == DataMode::None
                && (self.planned_data_bytes != 0 || self.data_label.is_some()))
        {
            return false;
        }
        let align = self.alignment_bytes / self.logical_sector_size;
        let mut bounds = Vec::new();
        for (i, p) in self.partitions.iter().enumerate() {
            let Some(size) = p
                .end
                .checked_sub(p.start)
                .and_then(|n| n.checked_add(1))
                .and_then(|n| n.checked_mul(self.logical_sector_size))
            else {
                return false;
            };
            if p.number != i + 1
                || p.size_bytes != size
                || !p.start.is_multiple_of(align)
                || !p
                    .end
                    .checked_add(1)
                    .is_some_and(|e| e.is_multiple_of(align))
            {
                return false;
            }
            bounds.push(Partition {
                name: p.name.clone(),
                start: p.start,
                end: p.end,
                type_guid: p.type_guid.clone(),
                attributes: p.attributes,
            });
        }
        validate_bounds(
            &bounds,
            self.target_capacity_bytes / self.logical_sector_size,
            self.logical_sector_size,
        )
        .is_ok()
            && self.partitions[2].size_bytes == self.planned_windows_bytes
            && self.partitions.get(4).map_or(0, |p| p.size_bytes) == self.planned_data_bytes
    }
}

pub fn validate_policy(p: &Policy, sector: u64) -> Result<(), String> {
    if sector == 0
        || p.alignment_bytes < sector
        || !p.alignment_bytes.is_power_of_two()
        || !p.alignment_bytes.is_multiple_of(sector)
        || p.profiles.is_empty()
        || (p.data_mode != DataMode::None
            && (p.data_min_bytes == 0
                || p.data_label.is_empty()
                || p.data_label.encode_utf16().count() > 32))
    {
        return Err("invalid alignment, profiles or data minimum".into());
    }
    let mut thresholds = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for f in &p.profiles {
        if f.name.is_empty()
            || !names.insert(&f.name)
            || !thresholds.insert(f.minimum_disk_bytes)
            || f.minimum_disk_bytes == 0 && p.schema_version != 1
            || f.minimum_windows_bytes < p.source_windows_bytes
            || f.preferred_windows_bytes < f.minimum_windows_bytes
            || !f.minimum_windows_bytes.is_multiple_of(p.alignment_bytes)
            || !f.preferred_windows_bytes.is_multiple_of(p.alignment_bytes)
        {
            return Err("invalid or duplicate allocation profile".into());
        }
    }
    Ok(())
}

pub fn plan(
    capacity: u64,
    sector: u64,
    source_bytes: u64,
    source: &[Partition],
    p: &Policy,
) -> Result<PartitionPlan, String> {
    let bad = || "partition arithmetic overflow or invalid policy".to_string();
    validate_policy(p, sector)?;
    if source.len() != 4 || !capacity.is_multiple_of(sector) || !source_bytes.is_multiple_of(sector)
    {
        return Err(bad());
    }
    validate_bounds(source, source_bytes / sector, sector)?;
    let align = p.alignment_bytes / sector;
    let bytes = |n: u64| n.checked_mul(sector).ok_or_else(bad);
    let count = |part: &Partition| {
        part.end
            .checked_sub(part.start)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(bad)
    };
    if source[2].start != p.windows_start
        || bytes(count(&source[2])?)? != p.source_windows_bytes
        || bytes(count(&source[3])?)? != p.recovery_bytes
        || source.iter().any(|part| {
            !part.start.is_multiple_of(align)
                || !part
                    .end
                    .checked_add(1)
                    .is_some_and(|end| end.is_multiple_of(align))
        })
    {
        return Err("source partition layout or alignment is invalid".into());
    }
    if capacity < source_bytes {
        return Err("RAW image exceeds disk capacity".into());
    }
    let f = p
        .profiles
        .iter()
        .filter(|f| capacity >= f.minimum_disk_bytes)
        .max_by_key(|f| f.minimum_disk_bytes)
        .ok_or("disk is below the smallest allocation profile")?;
    let total = capacity / sector;
    let table = 16384u64.checked_add(sector - 1).ok_or_else(bad)? / sector;
    let usable = total.checked_sub(table + 1).ok_or_else(bad)? / align * align;
    let recovery = p.recovery_bytes / sector;
    if !p.recovery_bytes.is_multiple_of(p.alignment_bytes) {
        return Err("recovery alignment unsupported".into());
    }
    let min_data = if p.data_mode == DataMode::None {
        0
    } else {
        p.data_min_bytes
    };
    // Round the reservation up to an alignment boundary.
    let data_sectors = min_data
        .checked_add(p.alignment_bytes - 1)
        .ok_or_else(bad)?
        / p.alignment_bytes
        * align;
    let available = usable
        .checked_sub(p.windows_start)
        .and_then(|n| n.checked_sub(recovery))
        .and_then(|n| n.checked_sub(data_sectors))
        .ok_or("insufficient space for Windows, Recovery and Data")?
        / align
        * align;
    let preferred = f.preferred_windows_bytes / sector;
    let c = if p.data_mode == DataMode::None {
        available
    } else {
        preferred.min(available)
    };
    if p.data_mode != DataMode::None && c < preferred && !f.allow_smaller {
        return Err("preferred Windows size does not fit; profile forbids reduction".into());
    }
    if bytes(c)? < f.minimum_windows_bytes || bytes(c)? < p.source_windows_bytes {
        return Err("Windows would fall below approved minimum".into());
    }
    let rstart = p.windows_start.checked_add(c).ok_or_else(bad)?;
    let dstart = rstart.checked_add(recovery).ok_or_else(bad)?;
    let end = usable.checked_sub(1).ok_or_else(bad)?;
    let mut source_plan = source[..2].to_vec();
    source_plan.push(Partition {
        name: "Windows C".into(),
        start: p.windows_start,
        end: rstart.checked_sub(1).ok_or_else(bad)?,
        type_guid: source[2].type_guid.clone(),
        attributes: source[2].attributes,
    });
    source_plan.push(Partition {
        name: "Recovery".into(),
        start: rstart,
        end: dstart.checked_sub(1).ok_or_else(bad)?,
        type_guid: source[3].type_guid.clone(),
        attributes: source[3].attributes,
    });
    if p.data_mode != DataMode::None {
        source_plan.push(Partition {
            name: "Data D".into(),
            start: dstart,
            end,
            type_guid: "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7".into(),
            attributes: Some(0),
        });
    }
    validate_bounds(&source_plan, total, sector)?;
    let mut partitions = Vec::new();
    for (i, part) in source_plan.iter().enumerate() {
        let size_bytes = bytes(count(part)?)?;
        let (filesystem, operation) = match i {
            0 => ("FAT32", "Preserve EFI"),
            1 => ("MSR", "Preserve MSR"),
            2 => ("NTFS", "Expand Windows"),
            3 => ("NTFS", "Relocate Recovery"),
            _ if p.data_mode == DataMode::RestoreBackup => ("NTFS", "Restore Data backup"),
            _ => ("NTFS", "Create empty Data"),
        };
        partitions.push(PlannedPartition {
            number: i + 1,
            name: part.name.clone(),
            start: part.start,
            end: part.end,
            size_bytes,
            type_guid: part.type_guid.clone(),
            attributes: part.attributes,
            filesystem: filesystem.into(),
            operation: operation.into(),
        });
    }
    let planned_data_bytes = partitions.get(4).map_or(0, |p| p.size_bytes);
    if planned_data_bytes < min_data {
        return Err("Data D is too small".into());
    }
    let planned_windows_bytes = bytes(c)?;
    let preferred_reduced = c < preferred;
    let reason = if p.data_mode == DataMode::None {
        "Windows uses remaining usable capacity; no separate Data partition".into()
    } else if preferred_reduced {
        "Profile permits reduction to preserve minimum Data capacity".into()
    } else {
        "Preferred Windows size fits".into()
    };
    Ok(PartitionPlan {
        schema_version: p.schema_version,
        selected_profile: f.name.clone(),
        data_mode: p.data_mode,
        data_label: (p.data_mode != DataMode::None).then(|| p.data_label.clone()),
        target_capacity_bytes: capacity,
        logical_sector_size: sector,
        alignment_bytes: p.alignment_bytes,
        preferred_windows_bytes: f.preferred_windows_bytes,
        minimum_windows_bytes: f.minimum_windows_bytes,
        planned_windows_bytes,
        planned_data_bytes,
        minimum_data_bytes: min_data,
        preferred_reduced,
        reason,
        partitions,
    })
}

pub fn validate_bounds(parts: &[Partition], total: u64, sector: u64) -> Result<(), String> {
    if sector == 0 {
        return Err("zero sector size".into());
    }
    let table = 16384u64.checked_add(sector - 1).ok_or("GPT overflow")? / sector;
    let mut previous = 2u64.checked_add(table).ok_or("GPT overflow")?;
    let limit = total
        .checked_sub(table + 1)
        .ok_or("disk too small for GPT")?;
    for p in parts {
        if p.start < previous || p.end < p.start || p.end >= limit {
            return Err(format!("invalid or overlapping {} boundaries", p.name));
        }
        previous = p.end.checked_add(1).ok_or("sector overflow")?;
    }
    Ok(())
}
