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
root=$(pwd -P)  # resolved, as the compiler records it (/tmp is a symlink on macOS)

# Keep this machine's absolute paths (panic locations, debug info) out of the binaries: rewrite
# them to short relative prefixes. When several match, rustc applies the last one.
remap() {
  printf '"--remap-path-prefix=%s=%s", ' \
    "$HOME" "~" \
    "${CARGO_HOME:-$HOME/.cargo}" "cargo" \
    "$(rustc --print sysroot)" "rust" \
    "$root" "viper"
}
host=$(rustc -vV | sed -n 's/^host: //p')

# Fails if a built file still contains an absolute path from this machine (or any home directory).
check_paths() {
  if LC_ALL=C grep -a -l -e "$HOME" -e "$root" -e "$(id -un)" "$@" ||
     LC_ALL=C grep -a -l -E '/(Users|home)/[^/[:space:]]+/|[A-Za-z]:\\(Users|Documents and Settings)\\' "$@"; then
    echo "build.sh: the files above contain an absolute path; refusing to ship them" >&2
    exit 1
  fi
}

build_mod() {
  (cd "$1" && cargo build --release --config "target.x86_64-pc-windows-msvc.rustflags=[$(remap)]")
  for dll in "$1"/target/x86_64-pc-windows-msvc/release/*.dll; do
    check_paths "$dll"
    cp "$dll" dist/
  done
}

mkdir -p dist
build_mod mods/examples/trainer
for extra in "$@"; do
  build_mod "$extra"
done
cargo build --release -p viper-patch --config "target.$host.rustflags=[$(remap)]"
check_paths target/release/viper-patch
# Replace rather than overwrite, so a running copy of the old binary is left alone.
cp target/release/viper-patch dist/.viper-patch.new && mv -f dist/.viper-patch.new dist/viper-patch
echo "built: $(ls dist | tr '\n' ' ')"
