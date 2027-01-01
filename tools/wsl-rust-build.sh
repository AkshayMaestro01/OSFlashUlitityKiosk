#!/usr/bin/env bash
set -euo pipefail
# Builds a copy on native WSL ext4. Never writes block devices.
src=$(cd "$(dirname "$0")/.." && pwd)
base=/tmp/osflash-rust-build
if [[ ! -e "$base" ]]; then mkdir -m 700 "$base"; fi
[[ -d "$base" && ! -L "$base" && $(stat -c %u "$base") == "$(id -u)" ]]
[[ $(findmnt -n -T "$base" -o FSTYPE) == ext4 ]] || exit 1
export CARGO_HOME="$base/cargo" RUSTUP_HOME="$base/rustup"
export PATH="$CARGO_HOME/bin:$PATH"
if [[ ! -e /lib/x86_64-linux-gnu/libX11.so && -e /lib/x86_64-linux-gnu/libX11.so.6 ]]; then
  mkdir -p "$base/lib"
  ln -sf /lib/x86_64-linux-gnu/libX11.so.6 "$base/lib/libX11.so"
  export LIBRARY_PATH="$base/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
fi
if [[ ! -x "$CARGO_HOME/bin/rustc" ]]; then
  curl --fail --location --proto '=https' --tlsv1.2 \
    https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init -o "$base/rustup-init"
  chmod 700 "$base/rustup-init"
  "$base/rustup-init" -y --no-modify-path --profile minimal --default-toolchain 1.97.0 --component clippy,rustfmt
fi
mkdir -p "$base/source"
cp "$src/Cargo.toml" "$src/Cargo.lock" "$base/source/"
cp -R "$src/src" "$src/assets" "$src/examples" "$base/source/"
cd "$base/source"
rustc --version
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
