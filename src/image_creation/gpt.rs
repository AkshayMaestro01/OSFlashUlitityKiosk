//! GPT construction for compact images. No block-device write interface.
use std::io::{Read, Seek, SeekFrom, Write};

const SECTOR: u64 = 512;
const ENTRIES: usize = 128;
const ENTRY_SIZE: usize = 128;
const TABLE_BYTES: usize = ENTRIES * ENTRY_SIZE;

#[derive(Clone)]
pub struct Entry([u8; ENTRY_SIZE]);

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
fn put32(b: &mut [u8], i: usize, n: u32) {
    b[i..i + 4].copy_from_slice(&n.to_le_bytes());
}
fn put64(b: &mut [u8], i: usize, n: u64) {
    b[i..i + 8].copy_from_slice(&n.to_le_bytes());
}
fn crc32(b: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in b {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

impl Entry {
    pub fn guid(&self, offset: usize) -> String {
        let b = &self.0[offset..offset + 16];
        format!(
            "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            u32::from_le_bytes(b[..4].try_into().unwrap()),
            u16::from_le_bytes(b[4..6].try_into().unwrap()),
            u16::from_le_bytes(b[6..8].try_into().unwrap()),
            b[8],
            b[9],
            b[10],
            b[11],
            b[12],
            b[13],
            b[14],
            b[15]
        )
    }
    pub fn attributes(&self) -> u64 {
        u64_at(&self.0, 48)
    }
    pub fn type_bytes(&self) -> [u8; 16] {
        self.0[..16].try_into().unwrap()
    }
    pub fn start(&self) -> u64 {
        u64_at(&self.0, 32)
    }
    pub fn end(&self) -> u64 {
        u64_at(&self.0, 40)
    }
    pub fn size(&self) -> Result<u64, String> {
        self.end()
            .checked_sub(self.start())
            .and_then(|v| v.checked_add(1))
            .and_then(|v| v.checked_mul(SECTOR))
            .ok_or_else(|| "Invalid partition size".into())
    }
    pub fn relocate(&self, start_bytes: u64, size_bytes: u64) -> Result<Self, String> {
        if !start_bytes.is_multiple_of(SECTOR)
            || size_bytes == 0
            || !size_bytes.is_multiple_of(SECTOR)
        {
            return Err("Partition must use whole sectors".into());
        }
        let start = start_bytes / SECTOR;
        let end = start
            .checked_add(size_bytes / SECTOR - 1)
            .ok_or("Partition overflow")?;
        let mut e = self.clone();
        put64(&mut e.0, 32, start);
        put64(&mut e.0, 40, end);
        Ok(e)
    }
}

#[derive(Clone)]
pub struct Gpt {
    pub(super) disk_guid: [u8; 16],
    pub entries: Vec<Entry>,
}

fn read_at<R: Read + Seek>(r: &mut R, lba: u64, buf: &mut [u8]) -> Result<(), String> {
    let offset = lba.checked_mul(SECTOR).ok_or("GPT offset overflow")?;
    r.seek(SeekFrom::Start(offset))
        .and_then(|_| r.read_exact(buf))
        .map_err(|e| e.to_string())
}

fn header<R: Read + Seek>(r: &mut R, lba: u64, last: u64) -> Result<([u8; 512], Vec<u8>), String> {
    let mut h = [0u8; 512];
    read_at(r, lba, &mut h)?;
    if &h[..8] != b"EFI PART"
        || u32_at(&h, 8) != 0x10000
        || u32_at(&h, 12) != 92
        || u64_at(&h, 24) != lba
        || u64_at(&h, 32) != if lba == 1 { last } else { 1 }
        || u32_at(&h, 80) != ENTRIES as u32
        || u32_at(&h, 84) != ENTRY_SIZE as u32
        || u64_at(&h, 40) < 34
        || u64_at(&h, 48) > last.saturating_sub(33)
    {
        return Err("Unsupported or invalid GPT header".into());
    }
    let expected = u32_at(&h, 16);
    put32(&mut h, 16, 0);
    if crc32(&h[..92]) != expected {
        return Err("GPT header CRC mismatch".into());
    }
    let table_lba = u64_at(&h, 72);
    if table_lba
        != if lba == 1 {
            2
        } else {
            last.checked_sub(32).ok_or("Disk too small")?
        }
    {
        return Err("Unsupported GPT table position".into());
    }
    let mut table = vec![0; TABLE_BYTES];
    read_at(r, table_lba, &mut table)?;
    if crc32(&table) != u32_at(&h, 88) {
        return Err("GPT entries CRC mismatch".into());
    }
    Ok((h, table))
}

impl Gpt {
    #[cfg(test)]
    pub(super) fn fixture(types: &[[u8; 16]], sizes: &[u64]) -> Self {
        let mut start = 1024 * 1024;
        let mut entries = Vec::new();
        for (i, (kind, size)) in types.iter().zip(sizes).enumerate() {
            let mut raw = [0u8; ENTRY_SIZE];
            raw[..16].copy_from_slice(kind);
            raw[16] = (i + 1) as u8;
            entries.push(Entry(raw).relocate(start, *size).unwrap());
            start += size + 1024 * 1024;
        }
        Self {
            disk_guid: [42; 16],
            entries,
        }
    }
    pub fn read<R: Read + Seek>(r: &mut R, bytes: u64) -> Result<Self, String> {
        if !bytes.is_multiple_of(SECTOR) || bytes / SECTOR < 68 {
            return Err("Invalid disk length".into());
        }
        let last = bytes / SECTOR - 1;
        let (primary, table) = header(r, 1, last)?;
        let (backup, backup_table) = header(r, last, last)?;
        if table != backup_table
            || primary[56..72] != backup[56..72]
            || primary[40..56] != backup[40..56]
        {
            return Err("Primary and backup GPT disagree".into());
        }
        let mut entries = Vec::new();
        for chunk in table.chunks_exact(ENTRY_SIZE) {
            if chunk[..16].iter().all(|b| *b == 0) {
                continue;
            }
            let e = Entry(chunk.try_into().unwrap());
            if e.start() < u64_at(&primary, 40)
                || e.end() > u64_at(&primary, 48)
                || e.end() < e.start()
                || e.0[16..32].iter().all(|b| *b == 0)
            {
                return Err("Invalid GPT partition bounds or identifier".into());
            }
            entries.push(e);
        }
        entries.sort_by_key(Entry::start);
        if entries
            .windows(2)
            .any(|w| w[0].end() >= w[1].start() || w[0].0[16..32] == w[1].0[16..32])
        {
            return Err("Overlapping partitions or duplicate partition identifiers".into());
        }
        for i in 0..entries.len() {
            if entries[i + 1..]
                .iter()
                .any(|e| e.0[16..32] == entries[i].0[16..32])
            {
                return Err("Duplicate partition identifier".into());
            }
        }
        Ok(Self {
            disk_guid: primary[56..72].try_into().unwrap(),
            entries,
        })
    }

    /// Write only to a caller-owned output stream. The caller must create a new regular file.
    pub fn write<W: Write + Seek>(&self, w: &mut W, bytes: u64) -> Result<(), String> {
        if !bytes.is_multiple_of(SECTOR) || bytes / SECTOR < 68 || self.entries.len() > ENTRIES {
            return Err("Invalid output disk size".into());
        }
        let last = bytes / SECTOR - 1;
        let mut table = vec![0u8; TABLE_BYTES];
        let mut end = 33;
        for (i, e) in self.entries.iter().enumerate() {
            if e.start() <= end || e.end() < e.start() || e.end() > last - 33 {
                return Err("Invalid output partition bounds".into());
            }
            end = e.end();
            table[i * ENTRY_SIZE..(i + 1) * ENTRY_SIZE].copy_from_slice(&e.0);
        }
        let mut mbr = [0u8; 512];
        mbr[446 + 4] = 0xee;
        mbr[447..450].copy_from_slice(&[0, 2, 0]);
        mbr[451..454].copy_from_slice(&[0xff, 0xff, 0xff]);
        put32(&mut mbr, 454, 1);
        put32(&mut mbr, 458, last.min(u32::MAX as u64) as u32);
        mbr[510..].copy_from_slice(&[0x55, 0xaa]);
        let make_header = |current, alternate, table_lba| {
            let mut h = [0u8; 512];
            h[..8].copy_from_slice(b"EFI PART");
            put32(&mut h, 8, 0x10000);
            put32(&mut h, 12, 92);
            put64(&mut h, 24, current);
            put64(&mut h, 32, alternate);
            put64(&mut h, 40, 34);
            put64(&mut h, 48, last - 33);
            h[56..72].copy_from_slice(&self.disk_guid);
            put64(&mut h, 72, table_lba);
            put32(&mut h, 80, ENTRIES as u32);
            put32(&mut h, 84, ENTRY_SIZE as u32);
            put32(&mut h, 88, crc32(&table));
            let crc = crc32(&h[..92]);
            put32(&mut h, 16, crc);
            h
        };
        for (offset, data) in [
            (0, mbr.as_slice()),
            (SECTOR, make_header(1, last, 2).as_slice()),
            (2 * SECTOR, table.as_slice()),
            ((last - 32) * SECTOR, table.as_slice()),
            (last * SECTOR, make_header(last, 1, last - 32).as_slice()),
        ] {
            w.seek(SeekFrom::Start(offset))
                .and_then(|_| w.write_all(data))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn round_trip_and_corruption() {
        let mut raw = [0u8; ENTRY_SIZE];
        raw[0] = 1;
        raw[16] = 2;
        let entry = Entry(raw).relocate(1024 * 1024, 1024 * 1024).unwrap();
        let g = Gpt {
            disk_guid: [3; 16],
            entries: vec![entry],
        };
        let size = 4 * 1024 * 1024;
        let mut disk = Cursor::new(vec![0; size as usize]);
        g.write(&mut disk, size).unwrap();
        let read = Gpt::read(&mut disk, size).unwrap();
        assert_eq!(read.entries[0].size().unwrap(), 1024 * 1024);
        disk.get_mut()[512 + 16] ^= 1;
        assert!(Gpt::read(&mut disk, size).is_err());
    }
}
