# Direct capture to DATA

Physical image creation defaults to direct capture. It writes Windows and Data
NTFSCLONE files to DATA and a small GPT carrier containing EFI, MSR and Recovery.
No ext4 optimization workspace is required for capture.

The Windows and Data partitions retain their original minimum sizes. A target
must fit both partitions plus the system partitions. Smaller-disk deployment
requires the older optimized capture workflow, available with
`OSFLASH_OPTIMIZED_CAPTURE=1` and its ext4 workspace requirements.

## IPC setup

Ensure DATA is mounted writable and has room for both clones and the system
partitions. The source Windows disk must be offline and unmounted. A protected
boot configuration requires a separate writable destination.

```bash
lsblk -o NAME,SIZE,FSTYPE,LABEL,RO,MOUNTPOINTS
findmnt /mnt/usb-data
df -h /mnt/usb-data
```

Set the approved storage policy in the kiosk service drop-in. The policy
creation instructions are in [physical-image-capture.md](physical-image-capture.md).
For the existing USB DATA mount:

```ini
[Service]
Environment=OSFLASH_DATA_DIR=/mnt/usb-data
Environment=OSFLASH_STORAGE_POLICY=/etc/os-flash-storage.json
```

No `OSFLASH_WORK_DIR` setting is needed for direct capture. Install the latest
Linux build and restart the kiosk service. Choose Create OS Image and validate.

## Restore compatibility

Direct images use manifest schema 3 and require the updated utility for flashing.
The small .img file is a GPT carrier with a Windows placeholder. Keep it together
with `windows.ntfsclone`, `data.ntfsclone` and `manifest.json`. The utility
restores both clones onto the target. Do not flash the .img by itself.

Test a restore to a disposable target before production use. Physical IPC capture
and restore have not been verified by automated tests.
