#[derive(Clone, Debug, PartialEq)]
pub struct Partition {
    pub name: String,
    pub start: u64,
    pub end: u64,
    pub type_guid: String,
    pub attributes: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub windows_start: u64,
    pub source_windows_bytes: u64,
    pub recovery_bytes: u64,
    pub data_min_bytes: u64,
    pub preferred_windows_bytes: u64,
    pub minimum_windows_bytes: u64,
    pub alignment_bytes: u64,
    pub allow_smaller: bool,
}

pub fn plan(
    capacity: u64,
    sector: u64,
    source_bytes: u64,
    source: &[Partition],
    p: &Policy,
) -> Result<Vec<Partition>, String> {
    let bad = || "partition arithmetic overflow or invalid policy".to_string();
    if sector == 0
        || p.alignment_bytes == 0
        || !p.alignment_bytes.is_multiple_of(sector)
        || !capacity.is_multiple_of(sector)
        || source.len() != 4
        || p.minimum_windows_bytes < p.source_windows_bytes
        || p.preferred_windows_bytes < p.minimum_windows_bytes
    {
        return Err(bad());
    }
    if capacity < source_bytes {
        return Err("RAW image exceeds disk capacity".into());
    }
    let align = p.alignment_bytes / sector;
    let sectors = |n: u64| {
        n.checked_add(sector - 1)
            .map(|v| v / sector)
            .ok_or_else(bad)
    };
    let total = capacity / sector;
    // Standard 128-entry GPT reserves 32 entry sectors plus the backup header.
    let table = 16384u64.checked_add(sector - 1).ok_or_else(bad)? / sector;
    let usable_end_exclusive = total.checked_sub(table + 1).ok_or_else(bad)? / align * align;
    let recovery = sectors(p.recovery_bytes)?;
    let data_min = sectors(p.data_min_bytes)?;
    let available_c = usable_end_exclusive
        .checked_sub(p.windows_start)
        .and_then(|n| n.checked_sub(recovery))
        .and_then(|n| n.checked_sub(data_min))
        .ok_or("insufficient space for Windows, recovery and full Data D")?
        / align
        * align;
    let preferred = sectors(p.preferred_windows_bytes)?;
    let c = preferred.min(available_c);
    if c < preferred && !p.allow_smaller {
        return Err("preferred Windows size does not fit; smaller policy disabled".into());
    }
    if c < sectors(p.minimum_windows_bytes)? {
        return Err("Windows would fall below approved minimum".into());
    }
    let rstart = p.windows_start.checked_add(c).ok_or_else(bad)?;
    let dstart = rstart.checked_add(recovery).ok_or_else(bad)?;
    let end = usable_end_exclusive.checked_sub(1).ok_or_else(bad)?;
    let mut result = source[..2].to_vec();
    result.push(Partition {
        name: "Windows C".into(),
        start: p.windows_start,
        end: rstart.checked_sub(1).ok_or_else(bad)?,
        type_guid: source[2].type_guid.clone(),
        attributes: source[2].attributes,
    });
    result.push(Partition {
        name: "Recovery".into(),
        start: rstart,
        end: dstart.checked_sub(1).ok_or_else(bad)?,
        type_guid: source[3].type_guid.clone(),
        attributes: source[3].attributes,
    });
    result.push(Partition {
        name: "Data D".into(),
        start: dstart,
        end,
        type_guid: "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7".into(),
        attributes: Some(0),
    });
    validate_bounds(&result, total, sector)?;
    if end
        .checked_sub(dstart)
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_mul(sector))
        .ok_or_else(bad)?
        < p.data_min_bytes
    {
        return Err("Data D is too small".into());
    }
    Ok(result)
}

pub fn validate_bounds(parts: &[Partition], total: u64, sector: u64) -> Result<(), String> {
    if sector == 0 {
        return Err("zero sector size".into());
    }
    let table = 16384u64.checked_add(sector - 1).ok_or("GPT overflow")? / sector;
    let first = 2u64.checked_add(table).ok_or("GPT overflow")?;
    let limit = total
        .checked_sub(table + 1)
        .ok_or("disk too small for GPT")?;
    let mut previous = first;
    for p in parts {
        if p.start < previous || p.end < p.start || p.end >= limit {
            return Err(format!("invalid or overlapping {} boundaries", p.name));
        }
        previous = p.end.checked_add(1).ok_or("sector overflow")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> Policy {
        Policy {
            windows_start: 239616,
            source_windows_bytes: 28991029248,
            recovery_bytes: 673185792,
            data_min_bytes: 94876205056,
            preferred_windows_bytes: 150 * 1024 * 1024 * 1024,
            minimum_windows_bytes: 28991029248,
            alignment_bytes: 1048576,
            allow_smaller: true,
        }
    }
    fn first() -> Vec<Partition> {
        vec![
            Partition {
                name: "EFI".into(),
                start: 2048,
                end: 206847,
                type_guid: "EFI".into(),
                attributes: Some(0),
            },
            Partition {
                name: "MSR".into(),
                start: 206848,
                end: 239615,
                type_guid: "MSR".into(),
                attributes: Some(0),
            },
            Partition {
                name: "Windows C".into(),
                start: 239616,
                end: 56862719,
                type_guid: "basic".into(),
                attributes: Some(0),
            },
            Partition {
                name: "Recovery".into(),
                start: 56862720,
                end: 58177535,
                type_guid: "recovery".into(),
                attributes: Some(1),
            },
        ]
    }
    #[test]
    fn hardware_raid_regression() {
        let p = plan(500061700096, 512, 29787947008, &first(), &policy()).unwrap();
        assert_eq!((p[2].start, p[2].end), (239616, 314812415));
        assert_eq!((p[3].start, p[3].end), (314812416, 316127231));
        assert_eq!((p[4].start, p[4].end), (316127232, 976680959));
    }
    #[test]
    fn smaller_raid() {
        let p = plan(256058064896, 512, 29787947008, &first(), &policy()).unwrap();
        assert!(p[2].end < 314812415);
    }
    #[test]
    fn too_small() {
        assert!(plan(1000000, 512, 29787947008, &first(), &policy()).is_err());
    }
    #[test]
    fn overlap() {
        let mut p = first();
        p[1].start = 2048;
        assert!(validate_bounds(&p, 1000000, 512).is_err());
    }
    #[test]
    fn overflow() {
        let mut p = policy();
        p.data_min_bytes = u64::MAX;
        assert!(plan(u64::MAX - 511, 512, 1, &first(), &p).is_err());
    }
}
