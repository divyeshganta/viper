#!/usr/bin/env sh
# Builds dist/:
#   viper_trainer.dll  the example mod, cross-built for x86_64-pc-windows-msvc
#   viper-patch        the patcher for this machine, with the example mod built in as its default
#
# Usage: ./build.sh [mod-dir ...]   (extra mod crates to build into dist/ as well)
# Needs a Rust toolchain; the Windows target is added with rustup if missing. No Windows SDK or
# MSVC linker is needed: mods link with rust-lld and use no system libraries.
set -eu
cd "$(dirname "$0")"
rustup target add x86_64-pc-windows-msvc >/dev/null 2>&1 || true

build_mod() {
  (cd "$1" && cargo build --release)
  for dll in "$1"/target/x86_64-pc-windows-msvc/release/*.dll; do
    cp "$dll" dist/
  done
}

mkdir -p dist
build_mod mods/examples/trainer
for extra in "$@"; do
  build_mod "$extra"
done
cargo build --release -p viper-patch
# Replace rather than overwrite, so a running copy of the old binary is left alone.
cp target/release/viper-patch dist/.viper-patch.new && mv -f dist/.viper-patch.new dist/viper-patch
echo "built: $(ls dist | tr '\n' ' ')"
