#[derive(Clone, Debug, PartialEq)]
pub struct Partition {
    pub name: String,
    pub start: u64,
    pub end: u64,
    pub type_guid: String,
    pub attributes: Option<u64>,
    pub unique_guid: Option<String>,
    pub gpt_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataMode {
    RestoreBackup,
    CreateEmpty,
}
impl DataMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::RestoreBackup => "RESTORE_BACKUP",
            Self::CreateEmpty => "CREATE_EMPTY",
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

pub const PLANNER_VERSION: u64 = 2;
pub const LAYOUT_POLICY: &str = "EFI_MSR_WINDOWS_DATA_RECOVERY";

pub fn valid_guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        && s.bytes().any(|b| b != b'0' && b != b'-')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Efi,
    Msr,
    Windows,
    Data,
    Recovery,
}
impl Role {
    pub fn number(self) -> usize {
        match self {
            Self::Efi => 1,
            Self::Msr => 2,
            Self::Windows => 3,
            Self::Data => 4,
            Self::Recovery => 5,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Efi => "EFI",
            Self::Msr => "MSR",
            Self::Windows => "Windows C",
            Self::Data => "Data D",
            Self::Recovery => "Recovery",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlannedPartition {
    pub role: Role,
    pub unique_guid: Option<String>,
    pub gpt_name: Option<String>,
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

#[derive(Clone, Debug, PartialEq)]
pub struct PartitionPlan {
    pub planner_version: u64,
    pub layout_policy: String,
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
    pub fn partition(&self, role: Role) -> Option<&PlannedPartition> {
        self.partitions.iter().find(|p| p.role == role)
    }
    pub fn valid(&self) -> bool {
        if self.planner_version != PLANNER_VERSION
            || self.layout_policy != LAYOUT_POLICY
            || self.partitions.len() != 5
            || self.logical_sector_size != 512
            || self.alignment_bytes != 1048576
            || !self.target_capacity_bytes.is_multiple_of(512)
            || self.planned_windows_bytes < self.minimum_windows_bytes
            || self.minimum_data_bytes == 0
            || self.planned_data_bytes < self.minimum_data_bytes
            || self.data_label.as_ref().is_none_or(|s| s.is_empty())
        {
            return false;
        }
        let roles = [
            Role::Efi,
            Role::Msr,
            Role::Windows,
            Role::Data,
            Role::Recovery,
        ];
        let align = self.alignment_bytes / self.logical_sector_size;
        let mut bounds = Vec::new();
        for (p, role) in self.partitions.iter().zip(roles) {
            let Some(size) = p
                .end
                .checked_sub(p.start)
                .and_then(|n| n.checked_add(1))
                .and_then(|n| n.checked_mul(self.logical_sector_size))
            else {
                return false;
            };
            if !valid_guid(&p.type_guid)
                || p.unique_guid.as_ref().is_some_and(|g| !valid_guid(g))
                || p.role != role
                || p.number != role.number()
                || p.name != role.name()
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
                unique_guid: p.unique_guid.clone(),
                gpt_name: p.gpt_name.clone(),
            });
        }
        if bounds
            .windows(2)
            .any(|w| w[0].end.checked_add(1) != Some(w[1].start))
        {
            return false;
        }
        let total = self.target_capacity_bytes / 512;
        let usable = total.checked_sub(33).map(|n| n / align * align);
        validate_bounds(&bounds, total, 512).is_ok()
            && bounds.last().and_then(|p| p.end.checked_add(1)) == usable
            && self
                .partition(Role::Windows)
                .is_some_and(|p| p.size_bytes == self.planned_windows_bytes)
            && self
                .partition(Role::Data)
                .is_some_and(|p| p.size_bytes == self.planned_data_bytes)
            && self
                .partition(Role::Recovery)
                .is_some_and(|p| p.type_guid == "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC")
    }
}

pub fn validate_policy(p: &Policy, sector: u64) -> Result<(), String> {
    if sector != 512
        || p.alignment_bytes != 1048576
        || p.alignment_bytes < sector
        || !p.alignment_bytes.is_power_of_two()
        || !p.alignment_bytes.is_multiple_of(sector)
        || p.profiles.is_empty()
        || (p.data_min_bytes == 0
            || p.data_label.is_empty()
            || p.data_label.encode_utf16().count() > 32)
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
    let min_data = p.data_min_bytes;
    let data_sectors = min_data
        .checked_add(p.alignment_bytes - 1)
        .ok_or_else(bad)?
        / p.alignment_bytes
        * align;
    let available = usable
        .checked_sub(p.windows_start)
        .and_then(|n| n.checked_sub(recovery))
        .and_then(|n| n.checked_sub(data_sectors))
        .ok_or("insufficient space for mandatory Data")?
        / align
        * align;
    let preferred = f.preferred_windows_bytes / sector;
    let c = preferred.min(available);
    if c < preferred && !f.allow_smaller {
        return Err("preferred Windows size does not fit; profile forbids reduction".into());
    }
    if bytes(c)? < f.minimum_windows_bytes || bytes(c)? < p.source_windows_bytes {
        return Err("Windows would fall below approved minimum".into());
    }
    let data_start = p.windows_start.checked_add(c).ok_or_else(bad)?;
    let recovery_start = usable.checked_sub(recovery).ok_or_else(bad)?;
    let end = usable.checked_sub(1).ok_or_else(bad)?;
    let mut win = source[2].clone();
    win.end = data_start.checked_sub(1).ok_or_else(bad)?;
    let data = Partition {
        name: Role::Data.name().into(),
        start: data_start,
        end: recovery_start.checked_sub(1).ok_or_else(bad)?,
        type_guid: "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7".into(),
        attributes: Some(0),
        unique_guid: None,
        gpt_name: Some("Data".into()),
    };
    let mut recovery_part = source[3].clone();
    recovery_part.start = recovery_start;
    recovery_part.end = end;
    let source_plan = vec![
        source[0].clone(),
        source[1].clone(),
        win,
        data,
        recovery_part,
    ];
    validate_bounds(&source_plan, total, sector)?;
    let roles = [
        Role::Efi,
        Role::Msr,
        Role::Windows,
        Role::Data,
        Role::Recovery,
    ];
    let mut partitions = Vec::new();
    for (part, role) in source_plan.iter().zip(roles) {
        let (filesystem, operation) = match role {
            Role::Efi => ("FAT32", "Preserve EFI"),
            Role::Msr => ("MSR", "Preserve MSR"),
            Role::Windows => ("NTFS", "Expand Windows"),
            Role::Recovery => ("NTFS", "Relocate Recovery"),
            Role::Data if p.data_mode == DataMode::RestoreBackup => ("NTFS", "Restore Data backup"),
            Role::Data => ("NTFS", "Create empty Data"),
        };
        let size_bytes = bytes(count(part)?)?;
        partitions.push(PlannedPartition {
            role,
            unique_guid: part.unique_guid.clone(),
            gpt_name: part.gpt_name.clone(),
            number: role.number(),
            name: role.name().into(),
            start: part.start,
            end: part.end,
            size_bytes,
            type_guid: part.type_guid.clone(),
            attributes: part.attributes,
            filesystem: filesystem.into(),
            operation: operation.into(),
        });
    }
    let planned_data_bytes = partitions
        .iter()
        .find(|p| p.role == Role::Data)
        .ok_or_else(bad)?
        .size_bytes;
    if planned_data_bytes < min_data {
        return Err("Data D is too small".into());
    }
    let planned_windows_bytes = bytes(c)?;
    let preferred_reduced = c < preferred;
    let reason = if preferred_reduced {
        "Profile permits reduction to preserve minimum Data capacity".into()
    } else {
        "Preferred Windows size fits".into()
    };
    let result = PartitionPlan {
        planner_version: PLANNER_VERSION,
        layout_policy: LAYOUT_POLICY.into(),
        schema_version: p.schema_version,
        selected_profile: f.name.clone(),
        data_mode: p.data_mode,
        data_label: Some(p.data_label.clone()),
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
    };
    if !result.valid() {
        return Err("invalid final partition plan".into());
    }
    Ok(result)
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
