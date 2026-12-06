#!/bin/bash
# Builds the Linux download: dist/yaplite-VERSION-linux-x86_64.tar.gz holding the
# binary, the licence, the README, the example config and the systemd unit, with
# a .sha256 beside it. Run from the repo root, inside the dev shell or with the
# build tools installed (see the README). The Docker image is the Dockerfile.
#
#   scripts/package.sh            build and pack
#   scripts/package.sh --no-build pack the release binary already built
#
# For a binary that runs on ordinary distributions (not the Nix one, which asks
# for Nix's glibc), build it in the Dockerfile and point YAPLITE_BIN at it:
#   c=$(podman create yaplite-rel) && podman cp $c:/usr/local/bin/yaplite ./yaplite-linux
#   YAPLITE_BIN=./yaplite-linux scripts/package.sh --no-build
# The Windows zip comes from scripts/build-windows.sh (cross build from Linux),
# then:  scripts/package.sh --windows   packs dist/yaplite-VERSION-windows-x86_64.zip
# (the exe is read from $CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release).
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=${CARGO_TARGET_DIR:-target}
if [ "${1:-}" = "--windows" ]; then
  exe=$target/x86_64-pc-windows-msvc/release/yaplite.exe
  [ -f "$exe" ] || { echo "no $exe: run scripts/build-windows.sh first" >&2; exit 1; }
  name=yaplite-$version-windows-x86_64
  out=dist/$name
  rm -rf "$out" "dist/$name.zip"; mkdir -p "$out"
  cp "$exe" LICENSE README.md yaplite.example.toml "$out/"
  cat > "$out/START-HERE.txt" <<'TXT'
Double-click yaplite.exe. The first time, your browser opens a setup page: scan
the QR code with the Discord app on your phone (Settings, Scan QR Code) and
confirm. Nothing to copy or paste. Then use Settings in the page for the rest.
Windows may warn about an unknown publisher: the program is not code-signed.
Your login is kept in %APPDATA%\yaplite, readable by your user account only.
If no browser opens, open a Command Prompt here and run: yaplite.exe login-url
TXT
  (cd dist && zip -qr "$name.zip" "$name")
  rm -rf "$out"
  ls -l "dist/$name.zip"
  exit 0
fi
[ "${1:-}" = "--no-build" ] || cargo build --release --locked
bin=${YAPLITE_BIN:-$target/release/yaplite}
[ -x "$bin" ] || { echo "no $bin: build first" >&2; exit 1; }
name=yaplite-$version-linux-$(uname -m)
out=dist/$name
rm -rf "$out"; mkdir -p "$out"
cp "$bin" "$out/yaplite"; cp LICENSE README.md yaplite.example.toml yaplite.service "$out/"
cat > "$out/START-HERE.txt" <<'TXT'
Run ./yaplite. The first time, your browser opens a setup page: scan the QR code
with the Discord app on your phone (Settings, Scan QR Code) and confirm. Nothing
to copy or paste. Then use Settings in the page for the rest.
If no browser opens, run: ./yaplite login-url
TXT
tar -C dist -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
rm -rf "$out"
ls -l "dist/$name.tar.gz"
