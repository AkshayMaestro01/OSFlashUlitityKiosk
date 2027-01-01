#!/usr/bin/env bash
set -euo pipefail
# Operates exclusively on files in a newly created disposable directory.
dir=$(mktemp -d /tmp/osflash-direct-test.XXXXXXXX)
trap 'rm -rf -- "$dir"' EXIT
truncate -s 64M "$dir/source.ntfs"
mkfs.ntfs -Q -F "$dir/source.ntfs" >/dev/null
ntfsclone --quiet --save-image --output "$dir/windows.ntfsclone" "$dir/source.ntfs"
ntfsclone --restore-image --no-action "$dir/windows.ntfsclone" >/dev/null
truncate -s 64M "$dir/restored.ntfs"
ntfsclone --restore-image --overwrite "$dir/restored.ntfs" "$dir/windows.ntfsclone" >/dev/null
ntfsinfo -m "$dir/restored.ntfs" >/dev/null
cmp "$dir/source.ntfs" "$dir/restored.ntfs"
echo "Disposable NTFSCLONE round trip passed"
