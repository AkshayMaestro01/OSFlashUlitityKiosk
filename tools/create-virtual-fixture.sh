#!/usr/bin/env bash
set -euo pipefail
umask 077
[[ $(id -u) == 0 ]] || { echo "Root required for disposable loop tests"; exit 1; }
base=$(mktemp -d /tmp/osflash-virtual.XXXXXX)
[[ $(findmnt -n -T "$base" -o FSTYPE) == ext4 ]] || { rmdir "$base"; exit 1; }
loop=
cleanup_loop() { if [[ -n "$loop" ]]; then losetup -d "$loop" || true; fi; }
trap cleanup_loop EXIT
echo "Disposable fixture: $base"
touch "$base/.osflash-disposable"
truncate -s 8G "$base/source.img"
sgdisk --clear \
  --new=1:2048:+100M --typecode=1:ef00 \
  --new=2:0:+16M --typecode=2:0c01 \
  --new=3:0:+4G --typecode=3:0700 \
  --new=4:0:+2G --typecode=4:0700 \
  --new=5:0:+512M --typecode=5:2700 "$base/source.img" >/dev/null
truncate -s 100M "$base/efi.part"
mkfs.vfat -F 32 "$base/efi.part" >/dev/null
truncate -s 4G "$base/windows.part"
truncate -s 2G "$base/data.part"
truncate -s 512M "$base/recovery.part"
mkfs.ntfs -Q -F -L Windows "$base/windows.part" >/dev/null 2>&1
mkfs.ntfs -Q -F -L Data "$base/data.part" >/dev/null 2>&1
mkfs.ntfs -Q -F -L Recovery "$base/recovery.part" >/dev/null 2>&1
printf 'Windows test file\n' > "$base/windows.txt"
printf 'Data test file\n' > "$base/data.txt"
ntfscp "$base/windows.part" "$base/windows.txt" /windows-test.txt
ntfscp "$base/data.part" "$base/data.txt" /data-test.txt
for pair in '1 efi' '3 windows' '4 data' '5 recovery'; do
  read -r num label <<< "$pair"
  start=$(sgdisk -i "$num" "$base/source.img" | awk '/First sector:/ {print $3}')
  dd if="$base/$label.part" of="$base/source.img" bs=512 seek="$start" conv=sparse,notrunc status=none
  rm -- "$base/$label.part"
done
sgdisk --verify "$base/source.img"
sha256sum "$base/source.img" > "$base/source.before.sha256"
start=$(sgdisk -i 3 "$base/source.img" | awk '/First sector:/ {print $3}')
loop=$(losetup --find --show --read-only --offset "$((start * 512))" --sizelimit 4294967296 "$base/source.img")
ntfsinfo -m "$loop" > "$base/windows-info.txt"
ntfsresize --info --no-progress-bar "$loop" > "$base/windows-resize-info.txt" 2>&1
echo "Fixture ready: $base"
echo "Source virtual bytes: $(stat -c %s "$base/source.img")"
echo "Allocated source bytes: $(du -B1 "$base/source.img" | cut -f1)"
