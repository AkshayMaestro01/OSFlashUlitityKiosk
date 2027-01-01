# OS Flash Utility

Native Rust kiosk utility for Ubuntu 24.04 (X11/Openbox), with a Win32 build for Windows. Linux implements the four-stage interface, validation and an offline flashing worker. The Windows build renders the initial screen and does not enumerate, validate or flash disks. The Linux flashing workflow requires disposable-VM and physical acceptance testing before production use.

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
- `manifest.v1.json` preserves the legacy schema 1 policy, including mandatory backup restoration.

Review exact filenames, sizes, source GPT boundaries and trusted checksums against your actual image. The sample checksums are null. FULL validation requires independently recorded SHA-256 values. The sample storage policy declares `storahci.sys` for standard SATA, has no additional approved PCI IDs, and blocks `8086:A77F`. Controller approval requires independent driver and boot verification.

Schema 2 uses `planning.allocation_profiles`, `alignment_bytes`, and `data`. The optional `partition_policy` accepts only `PRESERVE_WINDOWS_GPT`. Profile thresholds use exact bytes. The highest applicable threshold wins. These are deployment policies and do not represent universal Windows requirements.

| Profile | Minimum disk bytes | Preferred C | Minimum C | Allow reduction |
| --- | ---: | ---: | ---: | --- |
| 64GB | 60,000,000,000 | 45 GiB | 45 GiB | No |
| 128GB | 100,000,000,000 | 80 GiB | 80 GiB | No |
| 256GB_PLUS | 200,000,000,000 | 150 GiB | 100 GiB | Yes |

Disks below the lowest threshold are rejected. Available space must also fit the source Windows filesystem, Recovery, GPT structures and the selected Data minimum. Windows can never shrink below its source filesystem. CREATE_EMPTY reserves at least 8 GiB for NTFS Data, label Data, intended Windows letter D. RESTORE_BACKUP reserves at least the backup filesystem size (94,876,205,056 bytes in the example) and never shrinks it. Data is mandatory. NONE is rejected and no mode is automatically substituted.

Schema 1 retains its single preferred/minimum Windows size, allow_smaller setting and mandatory backup restoration. EFI and MSR boundaries and the Windows start are preserved. Recovery size, type, unique GUID and attributes are carried into the plan from the verified source GPT. The planner reserves both GPT copies and aligns boundaries to 1 MiB for the examples.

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

The source image has EFI, MSR, Windows and Recovery. The target always has EFI, MSR, Windows C, Data D and Recovery, in that order. C and D are adjacent and Recovery occupies the last aligned usable region. This removes Recovery from between C and D for future partition management. Windows Disk Management generally requires unallocated space immediately after a partition to extend it and cannot freely move partitions.

### Planning and report fields

The pure planner returns one structured plan using the verified target capacity. Validation, the UI and the JSON report share that result. The report's `planning` object contains planner version, layout policy, schema version, profile, Data mode, label and intended drive letter, capacity, sector size, alignment, preferred/minimum/planned C, minimum/planned D, reduction flag, reason and partitions. Each partition includes number, name, sector boundaries, byte size, type GUID, unique GUID when available, attributes, intended filesystem and descriptive operation. The existing `layout` field is retained.

## Checks and policy

QUICK is the default. FULL compares the RAW image with its independently recorded checksum and also checks the backup in RESTORE_BACKUP mode. QUICK reports checksum verification as Skipped. FULL fails if trusted checksums are absent or mismatched.

Validation checks root, x86_64, UEFI, required tools, available RAM and temporary space, DATA mount, manifest and source file sizes/readability, GPT integrity and partition bounds/types, NTFSCLONE using no-action when restoring a backup, target identity, physical backing protection, capacity, writable 512-byte logical sectors, mounts, swap, holders, signatures, RAID readiness, controller ancestry and partition planning. Existing signatures generate a data-loss warning. Unverified hardware RAID member health generates a warning. Conditional tools may generate warnings; all mandatory checks must pass. A report must be saved successfully to enable continuation.

Supported candidates are SATA disks, approved NVMe disks, SATA-presented H/W RAID1 and explicitly approved healthy MD RAID1 logical volumes. MD members and metadata containers are excluded. Unsupported or ambiguous topology, missing serial/WWN or RAID UUID, unknown controller ancestry, and unapproved controller IDs block validation. Hardware RAID member health cannot be verified through a generic logical disk.

Reports are written to `Backups/ValidationReports/<run-id>.json` only after DATA and target separation are established. A failed or cancelled run may have no report if safe storage cannot be established. The UI shows reasons and permits retry or return to disk selection. Mouse-wheel scrolling reviews the results. Click the mode control at the lower right to switch QUICK/FULL before starting.

## Manual kiosk test

1. Mount DATA and verify the directory structure and manifest. Ensure the report directory is writable and the kiosk user has root privileges.
2. Confirm the service inherits the correct `OSFLASH_DATA_DIR` and X11 environment. Restart the kiosk service after deployment.
3. Select Windows 11 IoT Enterprise. Confirm the boot/DATA disk is absent from the target list. Choose an unused test disk and proceed.
4. Click Validate. Watch results update without moving the mouse. Scroll through results and the proposed layout. Retry after correcting any reported issue.
5. Test a mounted target, missing source file, unsupported controller, and FULL mode without checksums. Each should block continuation. Avoid changing or unmounting production storage for testing.
6. Inspect reports and `journalctl -u os-flash-kiosk.service -b`. Confirm the preview shows EFI, MSR, Windows C, Data D, Recovery. Continue to Flash shows the validated layout for review and performs no writes.

## Safety and limitations

Validation performs read-only disk inspection. It never formats, restores, resizes, changes partitions, modifies RAID, changes firmware, unmounts filesystems or disables swap. Reports are the only intended writes. Linux controller/RAID discovery is conservative and may reject configurations whose ancestry cannot be established. Driver metadata is an operator attestation; the application does not inspect or inject Windows drivers. Hardware RAID health requires separate controller tooling. Validate on the actual IPC before deployment.

Step 4 requires explicit destructive confirmation and repeats validation immediately before writing. A past successful report alone never authorizes an overwrite.

## Deploying the updated kiosk binary

1. Build the Ubuntu release using the existing GitHub Actions workflow or on Ubuntu with `cargo build --release --locked`. Download the Linux artifact from the completed workflow.
2. Back up the installed kiosk executable and the existing manifest. Review the selected example and replace only the intended DATA image directory's `manifest.json` manually. Keep the original RAW image and any required backup. No manifest on the pendrive is modified by the application.
3. Stop `os-flash-kiosk.service`, install the Linux binary at the path used by `/usr/local/bin/os-flash-kiosk.sh`, then start the service. Check `systemctl status os-flash-kiosk.service` and `journalctl -u os-flash-kiosk.service -b`.
4. Verify `findmnt "$OSFLASH_DATA_DIR"` and the DATA layout. The report directory needs a writable DATA mount. Select an unused test disk, run QUICK, inspect the profile and layout, then run FULL with trusted checksums. Review `Backups/ValidationReports/` on DATA. Verify protected boot and RAID member disks remain excluded.

## Step 3 safety and limitations

Planning records intended operations only. Step 3 never writes to the target, changes GPT, resizes or formats filesystems, restores backups, modifies RAID or firmware, unmounts filesystems or disables swap. The intended D drive letter is assigned by Windows and must be verified after first boot.

## Mandatory target layout

| Target partition | Role | Source |
| --- | --- | --- |
| 1 | EFI | Source 1 |
| 2 | MSR | Source 2 |
| 3 | Windows C | Source 3, expanded if approved |
| 4 | Data D | New NTFS or validated backup |
| 5 | Recovery | Source 4, backed up and restored byte-for-byte |

The planner supports 512-byte logical sectors and 1 MiB alignment. The plan records its planner version and layout policy. Obsolete versions, incorrect order, gaps, insufficient Data and invalid bounds fail validation. The source RAW image remains unchanged. Windows drive letters are assigned by Windows and require first-boot verification.

## First-boot Windows Recovery verification

After deployment, open an elevated Command Prompt in Windows and run

```cmd
reagentc /info
```

Confirm Windows RE is enabled and the reported location refers to the intended disk and partition 5. Check the Data drive letter in Disk Management. Offline file verification alone cannot establish that WinRE boots.

If registration is incorrect, verify the correct Recovery partition and its `Recovery\WindowsRE\Winre.wim` first. With an administrator-approved maintenance window and a backup, assign a temporary drive letter to that partition using Disk Management or DiskPart. Use the actual letter in place of R below. Microsoft documents the supported registration commands.

```cmd
reagentc /disable
reagentc /setreimage /path R:\Recovery\WindowsRE
reagentc /enable
reagentc /info
```

Remove the temporary drive letter after verification. If the image is missing or commands fail, stop and consult the deployment administrator for a matching WinRE image. See https://learn.microsoft.com/windows-hardware/manufacture/desktop/reagentc-command-line-options .

## Step 4 flashing and shutdown

The Linux worker in `src/flash/linux.rs` consumes the existing validated plan. `src/flash.rs` controls sequencing and stops on the first failure. The UI requires a destructive confirmation and reruns validation, comparing target identity, source metadata and manifest, policy and the complete plan. The worker binds an open target descriptor, checks disk identity and topology repeatedly, and rejects protected, mounted, held, read-only or unsupported devices. Software RAID health and controller ancestry are checked through the existing validator; hardware RAID health and Windows storage drivers require independent verification. No RAID configuration is changed. Source metadata comparison is not a cryptographic check. Use FULL with independently trusted checksums where required.

The execution sequence is:

1. Inspect the target and save an existing GPT backup when readable. Clear signatures and write the RAW image. Read back all target image bytes and compare their SHA-256 with the source stream digest.
2. Relocate the secondary GPT to the target end and verify GPT. Save and verify raw EFI, MSR and source Recovery partitions on DATA.
3. Preview and verify the planned table, then write it and verify the kernel partition geometry. The final order is EFI, MSR, Windows, Data, Recovery. Windows and Data are adjacent. Recovery is restored to partition 5 and compared with the backup. EFI and MSR are verified.
4. Run NTFS checks and a resize dry run before expanding Windows. Create and label Data as NTFS or restore the configured NTFSCLONE backup and expand it. Verify filesystems and Windows files.
5. Inspect EFI boot files and existing firmware entries, synchronize and save the outcome. If no matching firmware entry is found, the UI advises manual firmware selection. The application does not create firmware entries or guarantee bootability.
6. After successful completion the operator may request graceful poweroff. Keep the USB connected until the machine is completely powered off, then remove it and power on manually. There is no verified live-media early-removal mechanism.

Cancellation is available during preflight only. Once writes may have started, do not interrupt power or disconnect storage. On failure the target may be unbootable. The worker stops, records the failure where possible and does not automatically roll back. A saved GPT alone cannot restore overwritten data. Review logs and revalidate before an explicitly authorized retry. Keep independent backups.

### Reports

On the configured DATA mount, inspect `Backups/FlashReports/<run-id>/` for `journal.jsonl`, `outcome.json`, `approved-validation.json`, `source-manifest.json`, GPT backups where available and raw system-partition backups. Reports are created on the USB DATA filesystem, which must be writable and have sufficient free space. A run interrupted by power loss may lack an outcome. The last durable journal entry helps identify the stage. Example outcome

```json
{"run_id":"example","validation_id":"example","stage":"Completed","modified":true,"target":"/dev/sda","planner_version":2,"data_mode":"CREATE_EMPTY","duration_ms":123456,"reason":null,"windows_first_boot":"Not tested","winre":"Verification pending","windows_consistency_check":"Verify on first boot"}
```

Service output is also available through `journalctl -u os-flash-kiosk.service -b`. A completed offline report does not certify Windows boot or WinRE.

### Deployment and acceptance

Build with the existing GitHub Actions workflow or on Ubuntu 24.04. Back up the installed binary and stop the kiosk service before replacing it. Install the Linux release binary at the path used by your kiosk script, for example

```bash
sudo systemctl stop os-flash-kiosk.service
sudo install -m 0755 target/release/os-flash-utility /opt/apps/os-flash-utility/os-flash-utility
sudo systemctl start os-flash-kiosk.service
sudo systemctl status os-flash-kiosk.service
```

Keep the existing manifest if it already uses the supported schema and policy. Check `OSFLASH_DATA_DIR`, mount state, package availability and source file sizes. No production image or manifest is modified by this implementation.

Use a disposable VM disk first. Confirm the selected disk and its serial, run validation, inspect the proposed five partitions, explicitly confirm the erase and check the journal, GPT, NTFS and first boot. Repeat for CREATE_EMPTY and RESTORE_BACKUP, different supported capacities, failure paths and approved RAID hardware. Do not use a production disk for acceptance. On a physically approved test IPC, independently verify backups and target identity, run the workflow, request shutdown only after completion, and remove the USB only after complete poweroff. Verify Windows boots from the intended disk with the USB removed. Test shutdown failure and retry in a disposable environment; never run shutdown from ordinary tests.

In an elevated Windows terminal check `reagentc /info`, inspect Disk Management for adjacent C and D and Recovery at the end, confirm Data's assigned letter and contents, and run `chkdsk C: /scan` and `chkdsk D: /scan`. Verify WinRE separately using the procedure above. Windows Disk Management can generally extend a volume into immediately following unallocated space; it cannot freely move partition boundaries in both directions.

### Limitations

Linux runtime, physical flashing, boot, RAID and shutdown acceptance require testing on the actual platform. The Windows build does not flash. The worker supports the validated 512-byte-sector GPT layout and clean, offline NTFS volumes. Hardware RAID member health and Windows driver compatibility remain operator responsibilities. The intended D letter is not guaranteed by the GPT or NTFS label. Shutdown uses systemd poweroff after a completed report and explicit operator action. Keep the USB attached until power is off.

### Shutdown troubleshooting

The kiosk is commonly booted from an installed Ubuntu root on the USB. A USB root cannot be removed while the system is running. The utility always uses the conservative power-off instruction, including on live media. It has no verified live-media removal hook and never fabricates a removal signal.

From SSH, collect diagnostics before another attempt if shutdown appears to hang

```bash
findmnt -o SOURCE,TARGET,FSTYPE,OPTIONS /
findmnt /mnt/usb-data
cat /proc/cmdline
systemctl status os-flash-kiosk.service
systemctl list-jobs
journalctl -b -u os-flash-kiosk.service
journalctl -b -1 -e
```

Use the configured DATA path if it differs. Check for a live installer removal prompt on the physical display, busy mounts, remaining child processes and service shutdown timeouts. For a live installation, follow its verified vendor-supported shutdown prompt. Do not unplug a running root filesystem or force poweroff to bypass a hang. The previous-boot journal is available only if persistent journaling is enabled.

For an approved shutdown acceptance test, finish a disposable installation, confirm the completed report, select Shutdown once, observe the physical display and wait for full poweroff before unplugging. If the request fails, inspect the journal and retry through the UI after resolving the cause. Do not request shutdown during a flash.


## Flash performance and failed installations

A failed run can leave the original four-partition image on the target. Seeing a 29 GB C volume does not establish that the five-partition plan was applied. Do not use an incomplete installation as production. Preserve the failed run's artifacts before retrying. A retry starts a new destructive installation and requires fresh validation and confirmation.

On Ubuntu, inspect the latest run with read-only commands

```bash
sudo ls -lt /mnt/usb-data/Backups/FlashReports
sudo lsblk -o NAME,SIZE,TYPE,FSTYPE,LABEL,PARTLABEL,PARTUUID,MOUNTPOINTS
```

Use the actual DATA mount and run ID below

```bash
RUN=/mnt/usb-data/Backups/FlashReports/REPLACE_WITH_RUN_ID
sudo cat "$RUN/outcome.json"
sudo tail -n 20 "$RUN/journal.jsonl"
sudo journalctl -u os-flash-kiosk.service -b --no-pager
```

If the machine has rebooted, try `journalctl -b -1 -u os-flash-kiosk.service` if persistent logging is enabled. Send the outcome, last journal entries and lsblk output for diagnosis. Reports can contain serial numbers and local paths. The last started or failed stage identifies where execution stopped. No automatic repair or resume is performed.

### Faster source and verification

The write path now reads ahead from the source with a bounded queue and hashes the source once while writing. Verification reads the target once and compares SHA-256, avoiding the former second full RAW read from USB. Target writes and target verification still cover the entire image. Use a release build for hashing performance. No specific speedup is guaranteed.

An optional zero-block bundle can reduce USB traffic when the image contains many all-zero 1 MiB blocks. The original RAW image remains required for GPT validation and is never modified. The bundle uses additional storage and may be nearly as large as the RAW image for nonzero data. Generate it once on a fast computer

```powershell
python tools/create_sparse_bundle.py "E:\path\windows-ipc-optimized.img"
```

This creates `windows-ipc-optimized.img.osfs` beside the RAW file without overwriting an existing bundle. Copy it alongside the original RAW on DATA. Compare the printed RAW SHA-256 with your independently trusted source hash, then manually set `image.sha256` in the existing manifest to that verified value. The script never edits the manifest.

To opt in, add `Environment=OSFLASH_USE_SPARSE=1` under `[Service]` in a systemd override for `os-flash-kiosk.service`, reload systemd and restart the kiosk. Remove the override or set the value to 0 to use the regular RAW path. Sparse mode requires a manifest SHA-256 and reconstructs and verifies the entire bundle before any target writes. It checks the streamed digest again during writing. Bundle preflight adds a read of the smaller bundle. QUICK avoids the separate full RAW checksum pass; sparse preflight still verifies the bundle against the manifest. FULL also reads the original RAW for its checksum.

The bundle omits zero blocks on USB only. It still writes reconstructed zeros to the target, preserving the exact RAW contents on a previously used disk. Measure the bundle size and stage durations to determine whether total time can be reduced by more than half on your IPC.

### Partition discovery after GPT changes

An IPC run stopped in RepairingGpt after GPT verification succeeded because a global `udevadm settle` timed out. The worker now waits up to 30 seconds for the selected target's expected partition numbers, parent and exact sector geometry after the kernel table reread. Unrelated udev activity no longer blocks the workflow. If the target partitions do not appear with the expected geometry, the worker still stops safely.

### Windows volume scheduled for check

If ExpandingWindows stops with "Volume is scheduled for check", the source Windows NTFS volume carries a consistency-check flag. This flag alone cannot establish that the filesystem is healthy. The preferred remedy is to check the reference Windows installation with `chkdsk C: /f`, complete any required reboot and checks, shut down cleanly, and capture a new offline image. Update its manifest size, layout and trusted SHA-256 as required.

For a reference image independently confirmed clean and approved for deployment, the kiosk supports an explicit scheduled-check exception. Set the trusted RAW SHA-256 in `image.sha256` in the manifest, then add the following systemd service override

```ini
[Service]
Environment=OSFLASH_ALLOW_SCHEDULED_NTFS_CHECK=1
```

Use `sudo systemctl edit os-flash-kiosk.service`, then `sudo systemctl daemon-reload` and restart the kiosk when no flash is active. The exception requires an exact scheduled-check diagnostic and a matching streamed RAW SHA-256. It performs read-only forced NTFS information and resize checks before the real resize. Other errors stop the installation. A matching hash establishes identity only, and these checks cannot replace Windows chkdsk or establish that the source was clean. Disable the override after the approved deployment. The utility never clears dirty flags or uses ntfsfix to bypass the check. Windows may run a consistency check on first boot after resizing.

The exception does not resume an interrupted installation. Preserve any needed target data and reports before a new explicitly confirmed full flash. An NTFS label visible in lsblk after a failed run can be a stale signature; it does not prove Data provisioning completed.

## Entire USB read-only boot mode

The kiosk supports an opt-in mode for a write-protected boot device. Set
`OSFLASH_READONLY_BOOT=1` in the kiosk service. The image and manifest remain
on the read-only DATA mount. Validation reports, flash journals and raw system
partition backups go to `/run/os-flash-work/Backups/` on tmpfs. The existing
writable-media mode remains available when the variable is unset.

The utility checks that DATA is mounted read-only, its backing disk and the
root backing disks are read-only according to Linux, no swap is active, and
the workspace is a root-owned writable tmpfs directory. It checks available
RAM and tmpfs capacity for system-partition backups. It refuses to proceed
when these checks fail. Linux's read-only flag cannot prove a physical switch
is engaged. The OS boot configuration must also protect EFI and other mounts.

### Prepare Ubuntu before locking the USB

Make a backup of the bootable USB and perform these changes while it is still
writable. Keep a recovery boot device available. Do not remount a running
root filesystem or enable hardware protection during a flash.

1. Install Ubuntu's overlayroot package with `sudo apt-get install overlayroot`.
   In `/etc/overlayroot.conf`, enable `overlayroot="tmpfs:swap=0,recurse=0"`.
   Inspect the installed file's comments for supported options, then rebuild
   the initramfs with `sudo update-initramfs -u -k all`. This puts runtime
   root changes in RAM. See https://packages.ubuntu.com/noble/overlayroot .
2. In `/etc/fstab`, edit the existing EFI and DATA entries to use `ro` and
   filesystem check pass 0. Keep their actual UUIDs and mount points. Keep
   DATA's `nosuid,nodev,noexec` options. Disable swap in the boot configuration
   and remove or comment out swap entries so no swap is active. Check for
   separate writable mounts on the USB.
3. Configure volatile journaling in
   `/etc/systemd/journald.conf.d/volatile.conf` with
   `[Journal]` followed by `Storage=volatile`. Other logging services must
   also use RAM or remote storage. See
   https://www.freedesktop.org/software/systemd/man/255/journald.conf.html .
4. Run `sudo systemctl edit os-flash-kiosk.service` and add the following
   under the editable section. Preserve any existing service settings.

```ini
[Service]
Environment=OSFLASH_READONLY_BOOT=1
RuntimeDirectory=os-flash-work
RuntimeDirectoryMode=0700
RuntimeDirectoryPreserve=yes
```

5. Install the updated Linux binary, shut down cleanly, and enable the
   pendrive's hardware write protection. Boot again. If the USB device does
   not expose its protection through Linux's block read-only flag, this mode
   will refuse to run. Do not bypass the check.

### Verify before flashing

```bash
findmnt -o SOURCE,TARGET,FSTYPE,OPTIONS /
findmnt -o SOURCE,TARGET,FSTYPE,OPTIONS /boot/efi
findmnt -o SOURCE,TARGET,FSTYPE,OPTIONS /mnt/usb-data
lsblk -o NAME,SIZE,TYPE,RO,MOUNTPOINTS
swapon --show
findmnt -T /run/os-flash-work
free -h
systemctl show os-flash-kiosk.service -p Environment
```

Expect an overlay root with a read-only base, read-only EFI and DATA, RO=1
for the USB disk, no swap entries, and tmpfs for the workspace. Check the
underlying root mount with `findmnt` if overlay details are unclear.
Run validation first and inspect `/run/os-flash-work/Backups/ValidationReports`.
Flash artifacts appear under `/run/os-flash-work/Backups/FlashReports`.

RAM reports and backups disappear on reboot or poweroff. Copy needed reports
to a separate machine over SSH before shutdown. Do not export them to the
protected USB or the target being flashed. Hardware protection is the final
barrier against writes by other operating-system services.
## OS image creation

The Linux kiosk includes a read-only source inspection wizard. A sparse
NTFSCLONE capture and restore pipeline has been tested on disposable virtual
disks. Physical capture remains disabled pending review.
See [image creation architecture and test results](docs/image-creation.md).
