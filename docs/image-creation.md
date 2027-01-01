# OS image creation

## Status and safety

The Linux kiosk provides a four-step source inspection and planning wizard.
Physical capture remains disabled pending review. An explicit disposable
fixture mode runs the tested capture pipeline with asynchronous progress,
elapsed time, transfer rate, estimated remaining time and sampled storage.
The tested capture
pipeline accepts only explicitly marked disposable regular-file fixtures under
Linux /tmp on ext4. There is no physical-disk capture entry point.

The wizard checks stable identity, protected disks, active mounts and swap,
assembled MD RAID health, GPT boundaries, supported partition layout, NTFS
allocation and resize limits. It rejects dirty NTFS and conservatively rejects
a Windows hibernation file. Disable hibernation and Fast Startup and fully shut
down Windows if this check blocks. Hardware RAID internal health and Windows
driver compatibility still require review. The preview cannot authorize capture.
Read-only boot mode cannot publish images to DATA.

## Tested capture architecture

The test attaches read-only loop mappings to a disposable GPT file. It uses
NTFSCLONE to capture allocated clusters, restores them into session-owned sparse
ext4 files, simulates and performs NTFS resizing on those files, then captures
Data separately as NTFSCLONE. The Windows copy is assembled with EFI, MSR and
Recovery into a compact sector-addressable RAW. GPT identifiers and attributes
are preserved. The output is verified by GPT readback and partition hashes.
The known scheduled-check flag caused by resizing is permitted only on the
private copy after consistency inspection.

The final RAW plus Data backup must fit allocated filesystem bytes, including
metadata, plus exactly 2,147,483,648 bytes. EFI allocation is derived from the
FAT table, NTFS allocation from cluster counts, and MSR is counted in full.
Temporary storage is additional. exFAT is never assumed to support sparse files.
The test reserves space conservatively and records sampled allocated workspace
blocks. Sampling is not a continuous filesystem quota.

The session publishes a complete directory under `OSImages` using a
no-replace rename. It includes the RAW, Data NTFSCLONE, schema 2 manifest,
SHA256SUMS and a JSON report. Failure and cancellation remove session-owned
staging. Hidden incomplete directories are excluded from the catalog.
Unexpected process termination can leave staging files for manual review.
Read-only loop mappings are held open after lazy detach so the kernel releases
them when the process exits.

## Reproduce the disposable test

On Ubuntu 24.04 install the following manually.

    sudo apt-get update
    sudo apt-get install ntfs-3g gdisk dosfstools util-linux mdadm udev libx11-dev build-essential

Install Rust 1.97 with rustfmt and Clippy. Run formatting, lint, unit tests and
the release build from a copy of the repository on native ext4. The kiosk
application also needs X11 and an X server to run.

Run the following as root on a disposable Linux development environment.
The fixture script creates its own sparse file under /tmp, checks that /tmp is
ext4, and prints the fixture path. It never accepts a physical source device.

    sudo bash tools/create-virtual-fixture.sh

With the Rust toolchain available, copy the repository into a native ext4 build
directory and run the ignored test there. The environment variable must identify
the exact fixture directory printed above.

    sudo env OSFLASH_VIRTUAL_FIXTURE=/tmp/osflash-virtual.XXXXXX \
      cargo test --release virtual_pipeline -- --ignored --nocapture
    sudo sha256sum --check /tmp/osflash-virtual.XXXXXX/source.before.sha256

The test restores onto new 2 GiB and 12 GiB regular-file targets, uses the
existing partition planner, expands private NTFS copies, and checks Windows
and Data test files. It also cancels a capture and verifies workspace cleanup.
The fixture contains test files and a FAT filesystem, not a bootable Windows
installation. The test does not establish Windows bootability.

For the WSL setup used during development, `tools/wsl-rust-build.sh` builds
an ext4 copy under /tmp and installs an isolated Rust toolchain there.
`tools/run-virtual-test.sh <fixture>` runs the test and source hash check.
Its optional `--reset` removes only that fixture's prior output directory.
The build helper uses the system X11 runtime link when the development symlink
is missing. It does not install system packages.

To exercise the kiosk wizard against the disposable fixture, launch the Linux
build as root in an authorized X11 session with
`OSFLASH_VIRTUAL_FIXTURE` set to the exact fixture directory. The wizard then
lists the virtual file only and offers **Create Test Image** after validation.
Output is confined to the fixture's `output/OSImages` directory. A missing or
invalid fixture fails closed. Unset the variable for normal read-only disk
inspection. The GUI itself has not been visually tested in WSL.

## Observed WSL results

Ubuntu 20.04.5, WSL2 kernel 6.6.87.2, root, approximately 8 GiB RAM.
The ext4 workspace had approximately 244.6 GB free before testing.
Read-only loop support and Device Mapper control were available. QEMU/NBD
utilities and the NBD device were absent. exFAT was not listed in the kernel
filesystem list, so the exFAT destination test was not run. Test Ubuntu 24.04
and exFAT separately before deployment.

| Metric | Bytes |
| --- | ---: |
| Source logical size | 8,589,934,592 |
| Source allocated file blocks | 35,688,448 |
| Filesystem used estimate | 54,986,752 |
| RAW | 750,780,416 |
| Data NTFSCLONE | 11,254,542 |
| Total payload | 762,034,958 |
| Maximum payload | 2,202,470,400 |
| Sampled peak temporary allocation | 44,626,944 |
| Workspace reservation | 167,369,728 |

The source SHA-256 matched before and after capture. GPT, partition readback
hashes, NTFSCLONE no-action verification, manifest loading and test-file
restoration passed. Both target sizes produced EFI, MSR, Windows, Data and
Recovery in order. These are synthetic filesystem tests.

## Remaining work

Production capture needs a reviewed physical-source protection and command
policy, complete controller/driver and EFI boot-file validation, persistent
structured validation reports, continuous storage accounting and a fully
integrated asynchronous capture progress and completion screen. The current
wizard provides read-only inspection and a review gate. No physical IPC capture
or cross-IPC boot test has been performed. A verified RAW alone does not prove
Windows will boot on another IPC. Activation, domain membership, drivers and
application licensing may require separate provisioning.

Before enabling physical capture, repeat the disposable tests on Ubuntu 24.04
with a real Windows test installation and a disposable exFAT destination,
exercise RAID and failure cases, and review all source-protection checks.
