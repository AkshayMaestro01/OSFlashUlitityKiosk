# Testing physical image capture

The current implementation supports GPT/UEFI disks with EFI, MSR, Windows,
Data and Recovery partitions, 512-byte logical sectors and clean NTFS volumes.
The source must be offline and unmounted. Capture reads the source and resizes
private copies in the workspace. It publishes the image, Data backup, manifest,
checksums and report to the destination.

## Prepare the kiosk

1. In Windows, complete any scheduled disk checks. Disable hibernation and Fast
   Startup, then fully shut down. Back up important data before testing.
2. Boot Ubuntu from the protected USB. Provide a separate writable destination
   mount and an ext4 workspace with enough free space for private NTFS copies.
   Both must be off the protected boot disk and the source disk. The workspace
   can share the destination device if it is ext4 and has sufficient space.
3. Check mounts and devices with `lsblk -o NAME,SIZE,TYPE,FSTYPE,RO,MOUNTPOINTS`
   and `df -h /mnt/capture-data /mnt/capture-work`. Replace the example paths
   with your actual mountpoints. The destination must be a mountpoint.
4. Supply an operator-approved storage policy JSON object. It contains
   `supported`, `approved_pci_ids`, `controller_drivers`,
   `required_boot_drivers` and `blocked_pci_ids`. A previously approved
   manifest's `storage` object can be reused only if its controller and
   Windows driver policy applies to this image.

For example, extract that object from a trusted, applicable manifest:

```bash
sudo python3 - /path/to/approved/manifest.json /etc/os-flash-storage.json <<'PY'
import json, os, sys
with open(sys.argv[1]) as f:
    policy = json.load(f)["storage"]
fd = os.open(sys.argv[2], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w") as f:
    json.dump(policy, f)
PY
```

Set these variables in the kiosk service drop-in with
`sudo systemctl edit os-flash-kiosk.service`:

```ini
[Service]
Environment=OSFLASH_DATA_DIR=/mnt/capture-data
Environment=OSFLASH_WORK_DIR=/mnt/capture-work
Environment=OSFLASH_STORAGE_POLICY=/etc/os-flash-storage.json
```

Keep the existing read-only boot setting if enabled. Install the Linux release
binary from the GitHub Actions build and restart the kiosk:

```bash
sudo systemctl daemon-reload
sudo systemctl restart os-flash-kiosk.service
sudo journalctl -u os-flash-kiosk.service -n 100 --no-pager
```

Choose Create OS Image, select the source, enter a name, validate, review and
create. Output is published under `/mnt/capture-data/OSImages/<name>/`.
The report and SHA256SUMS accompany the image. Validation can reject unsupported
layouts, dirty NTFS, insufficient space or unavailable tools. Do not force
access to dirty source volumes. Test restoring onto a disposable disk before
relying on a newly created image.

Physical capture has not been verified on an IPC by the automated test suite.
