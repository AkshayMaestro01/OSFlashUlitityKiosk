#!/usr/bin/env bash
set -euo pipefail
base=/tmp/osflash-rust-build
fixture=${1:?Pass the disposable fixture directory}
[[ "$fixture" == /tmp/osflash-virtual.* && -f "$fixture/.osflash-disposable" ]]
[[ $(realpath "$fixture") == "$fixture" && ! -L "$fixture/output" ]]
if [[ ${2:-} == --reset ]]; then
  rm -rf -- "$fixture/output"
fi
export CARGO_HOME="$base/cargo" RUSTUP_HOME="$base/rustup"
export PATH="$CARGO_HOME/bin:$PATH" LIBRARY_PATH="$base/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
cd "$base/source"
export OSFLASH_VIRTUAL_FIXTURE="$fixture"
cargo test --release virtual_pipeline -- --ignored --nocapture
sha256sum --check "$fixture/source.before.sha256"
