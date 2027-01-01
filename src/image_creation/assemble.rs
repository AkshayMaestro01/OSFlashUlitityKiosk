//! Assemble a compact RAW from a regular-file virtual disk and an already
//! optimized Windows filesystem file. This module cannot open devices for writing.
//! It does not resize NTFS or publish an image.
use super::{gpt::Gpt, plan, LayoutInput};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub(super) const EFI: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];
pub(super) const MSR: [u8; 16] = [
    0x16, 0xe3, 0xc9, 0xe3, 0x5c, 0x0b, 0xb8, 0x4d, 0x81, 0x7d, 0xf9, 0x2d, 0xf0, 0x02, 0x15, 0xae,
];
pub(super) const BASIC: [u8; 16] = [
    0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7,
];
pub(super) const RECOVERY: [u8; 16] = [
    0xa4, 0xbb, 0x94, 0xde, 0xd1, 0x06, 0x40, 0x4d, 0xa1, 0x6a, 0xbf, 0xd5, 0x01, 0x79, 0xd6, 0xac,
];

fn regular(path: &Path) -> Result<File, String> {
    if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err("Only regular virtual-disk files are accepted".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Input is not a regular file".into());
    }
    Ok(file)
}

fn copy_hash(
    src: &mut File,
    from: u64,
    dst: &mut File,
    to: u64,
    bytes: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<[u8; 32], String> {
    src.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
    dst.seek(SeekFrom::Start(to)).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut remaining = bytes;
    while remaining > 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        if !progress(n as u64) {
            return Err("Image assembly cancelled".into());
        }
        src.read_exact(&mut buf[..n])
            .and_then(|_| dst.write_all(&buf[..n]))
            .map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(hash.finalize().into())
}

fn hash_range(
    file: &mut File,
    offset: u64,
    bytes: u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<[u8; 32], String> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut remaining = bytes;
    while remaining > 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        if !progress(n as u64) {
            return Err("Image verification cancelled".into());
        }
        file.read_exact(&mut buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(hash.finalize().into())
}

/// Build a small GPT carrier for a direct NTFSCLONE capture. The Windows
/// partition is a placeholder and must be restored from its separately hashed
/// clone before the target is considered usable.
pub(super) fn direct_carrier(
    source: &mut File,
    original: &Gpt,
    output: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<u64, String> {
    if original.entries.len() != 5
        || original
            .entries
            .iter()
            .map(|e| e.type_bytes())
            .collect::<Vec<_>>()
            != [EFI, MSR, BASIC, BASIC, RECOVERY]
    {
        return Err("Unsupported direct capture layout".into());
    }
    let e = &original.entries;
    let align = |n: u64| {
        n.checked_add(super::ALIGNMENT - 1)
            .map(|v| v / super::ALIGNMENT * super::ALIGNMENT)
            .ok_or("Layout overflow")
    };
    let efi = super::ALIGNMENT;
    let msr = align(efi.checked_add(e[0].size()?).ok_or("Layout overflow")?)?;
    let win = align(msr.checked_add(e[1].size()?).ok_or("Layout overflow")?)?;
    let recovery = win.checked_add(super::ALIGNMENT).ok_or("Layout overflow")?;
    let total = align(
        recovery
            .checked_add(e[4].size()?)
            .and_then(|n| n.checked_add(33 * 512))
            .ok_or("Layout overflow")?,
    )?;
    let gpt = Gpt {
        disk_guid: original.disk_guid,
        entries: vec![
            e[0].relocate(efi, e[0].size()?)?,
            e[1].relocate(msr, e[1].size()?)?,
            e[2].relocate(win, super::ALIGNMENT)?,
            e[4].relocate(recovery, e[4].size()?)?,
        ],
    };
    let mut out = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|e| e.to_string())?;
    out.set_len(total).map_err(|e| e.to_string())?;
    gpt.write(&mut out, total)?;
    let mut hashes = Vec::new();
    for (index, offset) in [(0, efi), (1, msr), (4, recovery)] {
        let size = e[index].size()?;
        let hash = copy_hash(
            source,
            e[index].start().checked_mul(512).ok_or("Offset overflow")?,
            &mut out,
            offset,
            size,
            progress,
        )?;
        hashes.push((offset, size, hash));
    }
    out.sync_all().map_err(|e| e.to_string())?;
    Gpt::read(&mut out, total)?;
    for (offset, size, hash) in hashes {
        if hash_range(&mut out, offset, size, progress)? != hash {
            return Err("System partition readback mismatch".into());
        }
    }
    Ok(total)
}

/// The destination must not exist. Caller owns staging and must separately
/// verify any Data backup and the prepared NTFS filesystem before publication.
pub fn assemble(
    source: &Path,
    optimized_windows: &Path,
    output: &Path,
    input: &LayoutInput,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<(), String> {
    let source_file = regular(source)?;
    let source_bytes = source_file.metadata().map_err(|e| e.to_string())?.len();
    assemble_from(
        source_file,
        source_bytes,
        optimized_windows,
        output,
        input,
        progress,
    )
}

/// The caller opens and verifies the source read-only before handing it over.
pub(super) fn assemble_from(
    mut source: File,
    source_bytes: u64,
    optimized_windows: &Path,
    output: &Path,
    input: &LayoutInput,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<(), String> {
    let size = plan(input)?;
    let original = Gpt::read(&mut source, source_bytes)?;
    let types: Vec<_> = original.entries.iter().map(|e| e.type_bytes()).collect();
    if types != [EFI, MSR, BASIC, RECOVERY] && types != [EFI, MSR, BASIC, BASIC, RECOVERY] {
        return Err("Unsupported source GPT layout".into());
    }
    let recovery = original.entries.len() - 1;
    let entries = &original.entries;
    if entries[0].size()? != input.efi_bytes
        || entries[1].size()? != input.msr_bytes
        || entries[2].size()? != input.windows_source_bytes
        || entries[recovery].size()? != input.recovery_bytes
    {
        return Err("Source GPT does not match the size plan".into());
    }
    let mut windows = regular(optimized_windows)?;
    if windows.metadata().map_err(|e| e.to_string())?.len() != size.windows_bytes {
        return Err("Prepared Windows filesystem size does not match plan".into());
    }
    let efi_start = super::ALIGNMENT;
    let msr_start = (efi_start
        .checked_add(input.efi_bytes)
        .ok_or("Size overflow")?
        .checked_add(super::ALIGNMENT - 1)
        .ok_or("Size overflow")?
        / super::ALIGNMENT)
        * super::ALIGNMENT;
    let gpt = Gpt {
        disk_guid: original.disk_guid,
        entries: vec![
            entries[0].relocate(efi_start, input.efi_bytes)?,
            entries[1].relocate(msr_start, input.msr_bytes)?,
            entries[2].relocate(size.windows_start, size.windows_bytes)?,
            entries[recovery].relocate(size.recovery_start, input.recovery_bytes)?,
        ],
    };
    let mut out = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|e| format!("Create staging RAW: {e}"))?;
    let result = (|| {
        out.set_len(size.raw_bytes).map_err(|e| e.to_string())?;
        gpt.write(&mut out, size.raw_bytes)?;
        let ranges = [
            (0, efi_start, input.efi_bytes),
            (1, msr_start, input.msr_bytes),
            (2, size.windows_start, size.windows_bytes),
            (recovery, size.recovery_start, input.recovery_bytes),
        ];
        let mut hashes = Vec::new();
        for (index, dest, bytes) in ranges {
            let hash = if index == 2 {
                copy_hash(&mut windows, 0, &mut out, dest, bytes, progress)?
            } else {
                let offset = entries[index]
                    .start()
                    .checked_mul(512)
                    .ok_or("Offset overflow")?;
                copy_hash(&mut source, offset, &mut out, dest, bytes, progress)?
            };
            hashes.push((dest, bytes, hash));
        }
        out.sync_all().map_err(|e| e.to_string())?;
        let readback = Gpt::read(&mut out, size.raw_bytes)?;
        if readback.entries.len() != 4 {
            return Err("Output GPT verification failed".into());
        }
        for (offset, bytes, expected) in hashes {
            if hash_range(&mut out, offset, bytes, progress)? != expected {
                return Err("Partition readback checksum mismatch".into());
            }
        }
        Ok(())
    })();
    drop(out);
    if let Err(ref error) = result {
        if let Err(e) = fs::remove_file(output) {
            return Err(format!("{}; staging cleanup failed: {e}", error));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_creation::{Usage, ALIGNMENT as M};
    use std::sync::atomic::{AtomicU64, Ordering};
    static ID: AtomicU64 = AtomicU64::new(0);

    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn direct_carrier_preserves_system_partitions_and_uses_placeholder() {
        let dir = Temp(std::env::temp_dir().join(format!(
            "osflash-direct-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&dir.0).unwrap();
        let source_path = dir.0.join("source.img");
        let mut source = File::create(&source_path).unwrap();
        source.set_len(20 * M).unwrap();
        let original = Gpt::fixture(
            &[EFI, MSR, BASIC, BASIC, RECOVERY],
            &[M, M, 4 * M, 2 * M, M],
        );
        original.write(&mut source, 20 * M).unwrap();
        drop(source);
        let mut source = File::open(&source_path).unwrap();
        let output = dir.0.join("carrier.img");
        let size = direct_carrier(&mut source, &original, &output, &mut |_| true).unwrap();
        let mut out = File::open(output).unwrap();
        let gpt = Gpt::read(&mut out, size).unwrap();
        assert_eq!(gpt.entries.len(), 4);
        assert_eq!(gpt.entries[2].size().unwrap(), M);
        assert_eq!(gpt.entries[3].size().unwrap(), M);
        assert!(size < 20 * M);
    }

    #[test]
    fn regular_disk_assembly_preserves_source_and_cleans_cancelled_output() {
        let dir = Temp(std::env::temp_dir().join(format!(
            "osflash-assembly-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&dir.0).unwrap();
        let source = dir.0.join("source.img");
        let windows = dir.0.join("windows.bin");
        let output = dir.0.join("output.img");
        let mut disk = File::create(&source).unwrap();
        disk.set_len(20 * M).unwrap();
        Gpt::fixture(
            &[EFI, MSR, BASIC, BASIC, RECOVERY],
            &[M, M, 4 * M, 2 * M, M],
        )
        .write(&mut disk, 20 * M)
        .unwrap();
        disk.seek(SeekFrom::Start(M)).unwrap();
        disk.write_all(b"efi fixture").unwrap();
        disk.sync_all().unwrap();
        drop(disk);
        fs::write(&windows, vec![0x42; (2 * M) as usize]).unwrap();
        let before = Sha256::digest(fs::read(&source).unwrap());
        let input = LayoutInput {
            efi_bytes: M,
            msr_bytes: M,
            windows_source_bytes: 4 * M,
            windows_min_bytes: 2 * M,
            recovery_bytes: M,
            data_backup_bound: M,
            used: Usage {
                efi: M,
                msr: M,
                windows: M,
                data: M,
                recovery: M,
            },
        };
        assert!(assemble(&source, &windows, &output, &input, &mut |_| false).is_err());
        assert!(!output.exists());
        assemble(&source, &windows, &output, &input, &mut |_| true).unwrap();
        assert_eq!(before, Sha256::digest(fs::read(&source).unwrap()));
        let mut out = File::open(&output).unwrap();
        let length = out.metadata().unwrap().len();
        assert_eq!(Gpt::read(&mut out, length).unwrap().entries.len(), 4);
        assert!(assemble(&source, &windows, &output, &input, &mut |_| true).is_err());
        assert!(output.exists());
    }
}
