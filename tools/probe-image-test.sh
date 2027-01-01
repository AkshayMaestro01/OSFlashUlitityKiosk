#!/usr/bin/env bash
set -euo pipefail
base=$(mktemp -d /tmp/osflash-probe.XXXXXX)
loop=
cleanup() {
  if [[ -n "$loop" ]]; then losetup -d "$loop" || true; fi
  rm -rf -- "$base"
}
trap cleanup EXIT
[[ $(findmnt -n -T "$base" -o FSTYPE) == ext4 ]] || { echo "ext4 required"; exit 1; }
truncate -s 32M "$base/disposable.img"
if loop=$(losetup --find --show --read-only "$base/disposable.img"); then
  echo "Read-only loop available: $loop"
  blockdev --getro "$loop"
else
  loop=
  echo "Loop attachment unavailable"
fi
ntfsclone --help | head -35 || true
ntfsresize --help | head -35 || true
ntfsinfo --help | head -20 || true
if [[ -n ${1:-} ]]; then
  fixture=$(realpath "$1")
  [[ "$fixture" == /tmp/osflash-virtual.* && -f "$fixture/.osflash-disposable" ]]
  if [[ -n "$loop" ]]; then losetup -d "$loop"; loop=; fi
  start=$(sgdisk -i 3 "$fixture/source.img" | awk '/First sector:/ {print $3}')
  loop=$(losetup --find --show --read-only --offset "$((start * 512))" --sizelimit 4294967296 "$fixture/source.img")
  ntfsresize --info --no-progress-bar "$loop" > "$base/stdout" 2> "$base/stderr"
  echo "Resize minimum on stdout:"
  grep 'You might resize at' "$base/stdout" || true
  echo "Resize minimum on stderr:"
  grep 'You might resize at' "$base/stderr" || true
fi
