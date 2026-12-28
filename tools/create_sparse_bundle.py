#!/usr/bin/env python3
"""Create an optional OSFS sparse bundle without changing the source RAW image."""
import argparse
import hashlib
import os
import struct
from pathlib import Path

BLOCK = 1024 * 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    args = parser.parse_args()
    source = args.image.resolve(strict=True)
    if not source.is_file():
        parser.error("image must be a regular file")
    output = Path(str(source) + ".osfs")
    size = source.stat().st_size
    if size == 0:
        parser.error("image is empty")
    digest = hashlib.sha256()
    zeros = bytes(BLOCK)
    created = False
    try:
        with source.open("rb") as src, output.open("xb") as dst:
            created = True
            dst.write(b"OSFSB001" + struct.pack("<Q", size))
            remaining = size
            while remaining:
                block = src.read(min(BLOCK, remaining))
                if not block:
                    raise OSError("source ended early")
                digest.update(block)
                if block == zeros[:len(block)]:
                    dst.write(b"\x00")
                else:
                    dst.write(b"\x01")
                    dst.write(block)
                remaining -= len(block)
            if src.read(1):
                raise OSError("source grew during conversion")
            dst.flush()
            os.fsync(dst.fileno())
    except BaseException:
        if created:
            output.unlink(missing_ok=True)
        raise
    print(f"Bundle: {output}")
    print(f"RAW bytes: {size}")
    print(f"Bundle bytes: {output.stat().st_size}")
    print(f"RAW SHA-256: {digest.hexdigest()}")


if __name__ == "__main__":
    main()
