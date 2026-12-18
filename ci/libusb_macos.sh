#!/usr/bin/env bash
# libusb (LIBUSB_VERSION, default 1.0.30) built universal (arm64 + x86_64, macOS 11+) into <prefix>,
# for the app bundle (tool/package_macos.sh).
# Usage: ci/libusb_macos.sh <prefix>
. "$(dirname "$0")/lib.sh"
prefix="${1:?usage: ci/libusb_macos.sh <prefix>}"
v="${LIBUSB_VERSION:-1.0.30}"
need curl tar make clang lipo
if [ -f "$prefix/lib/libusb-1.0.0.dylib" ] && lipo -archs "$prefix/lib/libusb-1.0.0.dylib" | grep -q x86_64; then
  echo "libusb: $prefix (built before)"
  exit 0
fi
src="$tmp/libusb-src"
rm -rf "$src" && mkdir -p "$src"
curl -fsSL -o "$src/libusb.tar.bz2" "https://github.com/libusb/libusb/releases/download/v$v/libusb-$v.tar.bz2"
tar -xjf "$src/libusb.tar.bz2" -C "$src"
(cd "$src/libusb-$v" &&
  ./configure --disable-dependency-tracking --disable-static --prefix="$prefix" \
    CFLAGS="-arch arm64 -arch x86_64 -mmacosx-version-min=11.0 -O2" LDFLAGS="-arch arm64 -arch x86_64 -mmacosx-version-min=11.0" &&
  make -j"$jobs" && make install)
lipo -archs "$prefix/lib/libusb-1.0.0.dylib"
