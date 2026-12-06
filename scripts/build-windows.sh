#!/bin/bash
# Cross-builds yaplite.exe for x86_64-pc-windows-msvc on Linux, with the same
# toolchain Yapfast uses (cargo-xwin, clang, LiveKit's prebuilt Windows
# libwebrtc), all from the Nix shell in nix/. Needs Nix with flakes.
# The exe lands in $CARGO_TARGET_DIR (default ./target)/x86_64-pc-windows-msvc/release.
set -euo pipefail
cd "$(dirname "$0")/.."
export NIX_CONFIG="experimental-features = nix-command flakes"
export CARGO_INCREMENTAL=0
nix develop path:./nix#windows --command bash -c '
  set -euo pipefail
  export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
  rustup target add x86_64-pc-windows-msvc
  # The same flags Yapfast uses: static CRT, and no build-machine paths in the exe.
  export CARGO_ENCODED_RUSTFLAGS=$(printf "%s\x1f%s\x1f%s" -Ctarget-feature=+crt-static "--remap-path-prefix=$HOME=/home" "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo")
  eval "$(cargo xwin env --target x86_64-pc-windows-msvc)"
  export BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_msvc="${BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_msvc:-} --target=x86_64-pc-windows-msvc"
  # The same for C code (aws-lc), which clang-cl takes as /clang: flags.
  maps="/clang:-ffile-prefix-map=$HOME=/home /clang:-ffile-prefix-map=${CARGO_HOME:-$HOME/.cargo}=/cargo"
  export CFLAGS_x86_64_pc_windows_msvc="${CFLAGS_x86_64_pc_windows_msvc:-} $maps"
  export CXXFLAGS_x86_64_pc_windows_msvc="${CXXFLAGS_x86_64_pc_windows_msvc:-} $maps"
  cargo build --locked --release --target x86_64-pc-windows-msvc
'
