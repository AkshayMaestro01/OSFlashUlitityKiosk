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

## Manifest schema v1

The example declares OS, architecture, boot mode, GPT format, 512-byte logical sectors, RAW and NTFSCLONE filenames and exact sizes, four source partitions with type GUIDs and sector bounds, optional SHA-256 values, planning policy and storage compatibility metadata. Optional partition `attributes` may be an unsigned integer; source GPT attributes are read and carried into the proposed layout. SHA-256 values are null until independently recorded and trusted.

The sample requires the AHCI boot driver `storahci.sys` for standard SATA. This is a proposed profile declaration for operator review, not verification of the driver inside the image. For additional controllers, populate `approved_pci_ids` with verified PCI vendor:device IDs and `controller_drivers` with matching driver-name arrays keyed by uppercase ID. Include those drivers in `required_boot_drivers`. Approval must come from independent image/boot testing. The blocked list includes `8086:A77F`. The example does not approve Intel RST or NVMe controller IDs.

The preferred C size is 150 GiB. The sample disables smaller layouts. To permit smaller disks, explicitly set `allow_smaller` and an approved `minimum_windows_bytes`. The example floor equals the original C partition size and requires operator review. D must retain at least 94,876,205,056 bytes. GPT overhead is reserved and boundaries are aligned to 1 MiB.

## Checks and policy

QUICK is the default. FULL additionally compares both files with independently recorded manifest checksums. QUICK reports checksum verification as Skipped. FULL fails if trusted checksums are absent or mismatched.

Validation checks root, x86_64, UEFI, required tools, available RAM and temporary space, DATA mount, manifest and source file sizes/readability, GPT integrity and partition bounds/types, NTFSCLONE using no-action, target identity, physical backing protection, capacity, writable 512-byte logical sectors, mounts, swap, holders, signatures, RAID readiness, controller ancestry and partition planning. Existing signatures generate a data-loss warning. Unverified hardware RAID member health generates a warning. Conditional future tools may generate warnings; all mandatory checks must pass. A report must be saved successfully to enable continuation.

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
