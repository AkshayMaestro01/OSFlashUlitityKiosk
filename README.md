# OS Flash Utility

Native Rust kiosk utility for Ubuntu 24.04 (X11/Openbox), with a Win32 build for Windows. Linux implements the four-stage interface and read-only target validation. The Windows build renders the initial screen and does not enumerate or validate disks. Flashing is unimplemented on both platforms.

## Build

On Windows install Rust (https://rustup.rs/) and Visual Studio Build Tools with the C++ workload and Windows SDK.

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

GitHub Actions builds Windows and Ubuntu artifacts under Actions → Build desktop applications → Run workflow. Pushes and pull requests also build automatically. On Ubuntu install build dependencies with `sudo apt-get install build-essential libx11-dev`. Runtime needs X11/Openbox and libX11.

## DATA setup

Set `OSFLASH_DATA_DIR` to the **mount point** of the application DATA filesystem. The default is `/mnt/usb-data`. The kiosk service must inherit the variable, for example by adding `Environment=OSFLASH_DATA_DIR=/mnt/usb-data` to its systemd service and restarting it after editing the unit.

```text
DATA/
  Apps/
  OSImages/Windows11IoTEnterpriseLTSC/
    manifest.json
    windows-ipc-optimized.img
    transcend-original-data.ntfsclone
  Backups/ValidationReports/
  Documents/
```

The example manifest is in `examples/Windows11IoTEnterpriseLTSC/manifest.json`. Copy it to the image directory and review the policy before use. No image or backup files are bundled. The DATA mount must be writable for reports; a previously read-only mount will cause validation to fail at report storage. The application never remounts anything. Mount the DATA partition through your system configuration, using its actual UUID. Verify with `findmnt "$OSFLASH_DATA_DIR"` (or the configured mount path).

Ubuntu packages for the workflow:

```bash
sudo apt-get update
sudo apt-get install util-linux coreutils procps gdisk ntfs-3g mdadm efibootmgr parted udev pciutils
```

These are manual installation instructions. The application does not install packages or require network access.

## Validation architecture

- `image_catalog.rs` reads and validates the versioned local manifest and confines source paths to the image directory.
- `disk.rs` parses structured lsblk topology, captures stable identities, protects the physical disks backing the running root and DATA files, and checks mounts, swap and holders. The chooser excludes protected disks and physical members.
- `command_runner.rs` runs explicit argument lists with a C locale, bounded output, timeout and cancellation. Tests substitute a mock runner.
- `validation.rs` runs checks on a worker thread, sends progress to the X11 UI thread, rejects concurrent runs and invalidates results on navigation or selection changes.
- `partition_plan.rs` uses checked integer arithmetic to calculate a proposed layout. It never writes a partition table.
- `ui.rs` renders the existing blue interface, status colors, scrollable results and proposed layout.

## Manifest schemas and dynamic planning

Copy one complete example to the image directory as `manifest.json`.

- `examples/Windows11IoTEnterpriseLTSC/manifest.json` is schema 2, CREATE_EMPTY.
- `manifest.restore-backup.json` uses RESTORE_BACKUP and requires the NTFSCLONE file.
- `manifest.none.json` uses NONE and has no Data partition.
- `manifest.v1.json` preserves the legacy schema 1 policy, including mandatory backup restoration.

Review exact filenames, sizes, source GPT boundaries and trusted checksums against your actual image. The sample checksums are null. FULL validation requires independently recorded SHA-256 values. The sample storage policy declares `storahci.sys` for standard SATA, has no additional approved PCI IDs, and blocks `8086:A77F`. Controller approval requires independent driver and boot verification.

Schema 2 uses `planning.allocation_profiles`, `alignment_bytes`, and `data`. The optional `partition_policy` accepts only `PRESERVE_WINDOWS_GPT`. Profile thresholds use exact bytes. The highest applicable threshold wins. These are deployment policies and do not represent universal Windows requirements.

| Profile | Minimum disk bytes | Preferred C | Minimum C | Allow reduction |
| --- | ---: | ---: | ---: | --- |
| 64GB | 60,000,000,000 | 45 GiB | 45 GiB | No |
| 128GB | 100,000,000,000 | 80 GiB | 80 GiB | No |
| 256GB_PLUS | 200,000,000,000 | 150 GiB | 100 GiB | Yes |

Disks below the lowest threshold are rejected. Available space must also fit the source Windows filesystem, Recovery, GPT structures and the selected Data minimum. Windows can never shrink below its source filesystem. CREATE_EMPTY reserves at least 8 GiB for NTFS Data, label Data, intended Windows letter D. RESTORE_BACKUP reserves at least the backup filesystem size (94,876,205,056 bytes in the example) and never shrinks it. NONE uses the remaining space for C and places Recovery at its end. No mode is automatically substituted.

Schema 1 retains its single preferred/minimum Windows size, allow_smaller setting and mandatory backup restoration. EFI and MSR boundaries and the Windows start are preserved. Recovery size, type and attributes are preserved. The planner reserves both GPT copies and aligns boundaries to 1 MiB for the examples.

### Expected CREATE_EMPTY layouts

All examples use the provided source layout, 512-byte sectors, EFI 100 MiB, MSR 16 MiB and Recovery 642 MiB. Actual disk capacity is taken from the verified logical device, including for RAID.

| Target bytes | Profile | C GiB | D bytes | D GiB |
| ---: | --- | ---: | ---: | ---: |
| 64,000,000,000 | 64GB | 45 | 14,885,584,896 | 13.86 |
| 128,035,676,160 | 128GB | 80 | 41,340,108,800 | 38.50 |
| 256,058,064,896 | 256GB_PLUS | 150 | 94,199,873,536 | 87.73 |
| 500,061,700,096 | 256GB_PLUS | 150 | 338,203,508,736 | 314.98 |
| 1,000,204,886,016 | 256GB_PLUS | 150 | 838,346,997,760 | 780.77 |
| 2,000,000,000,000 | 256GB_PLUS | 150 | 1,838,142,193,664 | 1711.90 |

The specified 128 GB sector boundaries yield 41,340,108,800 bytes for D. The separately supplied 41,340,059,648-byte estimate differs by 49,152 bytes. The sector boundaries are preserved in the regression test.

### Planning and report fields

The pure planner returns one structured plan using the verified target capacity. Validation, the UI and the JSON report share that result. The report's `planning` object contains schema version, profile, Data mode, label and intended drive letter, capacity, sector size, alignment, preferred/minimum/planned C, minimum/planned D, reduction flag, reason and partitions. Each partition includes number, name, sector boundaries, byte size, type GUID, attributes, intended filesystem and descriptive operation. The existing `layout` field is retained.

## Checks and policy

QUICK is the default. FULL compares the RAW image with its independently recorded checksum and also checks the backup in RESTORE_BACKUP mode. QUICK reports checksum verification as Skipped. FULL fails if trusted checksums are absent or mismatched.

Validation checks root, x86_64, UEFI, required tools, available RAM and temporary space, DATA mount, manifest and source file sizes/readability, GPT integrity and partition bounds/types, NTFSCLONE using no-action when restoring a backup, target identity, physical backing protection, capacity, writable 512-byte logical sectors, mounts, swap, holders, signatures, RAID readiness, controller ancestry and partition planning. Existing signatures generate a data-loss warning. Unverified hardware RAID member health generates a warning. Conditional future tools may generate warnings; all mandatory checks must pass. A report must be saved successfully to enable continuation.

Supported candidates are SATA disks, approved NVMe disks, SATA-presented H/W RAID1 and explicitly approved healthy MD RAID1 logical volumes. MD members and metadata containers are excluded. Unsupported or ambiguous topology, missing serial/WWN or RAID UUID, unknown controller ancestry, and unapproved controller IDs block validation. Hardware RAID member health cannot be verified through a generic logical disk.

Reports are written to `Backups/ValidationReports/<run-id>.json` only after DATA and target separation are established. A failed or cancelled run may have no report if safe storage cannot be established. The UI shows reasons and permits retry or return to disk selection. Mouse-wheel scrolling reviews the results. Click the mode control at the lower right to switch QUICK/FULL before starting.

## Manual kiosk test

1. Mount DATA and verify the directory structure and manifest. Ensure the report directory is writable and the kiosk user has root privileges.
2. Confirm the service inherits the correct `OSFLASH_DATA_DIR` and X11 environment. Restart the kiosk service after deployment.
3. Select Windows 11 IoT Enterprise. Confirm the boot/DATA disk is absent from the target list. Choose an unused test disk and proceed.
4. Click Validate. Watch results update without moving the mouse. Scroll through results and the proposed layout. Retry after correcting any reported issue.
5. Test a mounted target, missing source file, unsupported controller, and FULL mode without checksums. Each should block continuation. Avoid changing or unmounting production storage for testing.
6. Inspect reports and `journalctl -u os-flash-kiosk.service -b`. Continue to Flash is a placeholder after success and performs no writes.

## Safety and limitations

Validation performs read-only disk inspection. It never formats, restores, resizes, changes partitions, modifies RAID, changes firmware, unmounts filesystems or disables swap. Reports are the only intended writes. Linux controller/RAID discovery is conservative and may reject configurations whose ancestry cannot be established. Driver metadata is an operator attestation; the application does not inspect or inject Windows drivers. Hardware RAID health requires separate controller tooling. Validate on the actual IPC before deployment.

Step 4 remains unimplemented. Before any future write, require explicit destructive confirmation and fresh source identity, target identity, mount, dependency and RAID checks immediately before writing. A past successful report is never authorization to overwrite a disk.

## Deploying the updated kiosk binary

1. Build the Ubuntu release using the existing GitHub Actions workflow or on Ubuntu with `cargo build --release --locked`. Download the Linux artifact from the completed workflow.
2. Back up the installed kiosk executable and the existing manifest. Review the selected example and replace only the intended DATA image directory's `manifest.json` manually. Keep the original RAW image and any required backup. No manifest on the pendrive is modified by the application.
3. Stop `os-flash-kiosk.service`, install the Linux binary at the path used by `/usr/local/bin/os-flash-kiosk.sh`, then start the service. Check `systemctl status os-flash-kiosk.service` and `journalctl -u os-flash-kiosk.service -b`.
4. Verify `findmnt "$OSFLASH_DATA_DIR"` and the DATA layout. The report directory needs a writable DATA mount. Select an unused test disk, run QUICK, inspect the profile and layout, then run FULL with trusted checksums. Review `Backups/ValidationReports/` on DATA. Verify protected boot and RAID member disks remain excluded.

## Step 3 safety and limitations

Planning records intended operations only. Step 3 never writes to the target, changes GPT, resizes or formats filesystems, restores backups, modifies RAID or firmware, unmounts devices or disables swap. The only intended writes are validation reports on verified DATA storage. The intended D drive letter requires future Windows-aware provisioning and is not guaranteed by GPT alone.

Step 4 remains a placeholder. A future implementation needs explicit destructive confirmation, fresh identity and topology checks, and a separately reviewed write/restore/resize workflow. Generic hardware RAID health and Windows boot-driver compatibility still require independent verification on the IPC.
