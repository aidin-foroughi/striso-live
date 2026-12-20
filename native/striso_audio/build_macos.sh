#!/bin/sh
# Build libstriso_audio.dylib and libstriso_audio_testing.dylib for macOS (CMakeLists.txt):
# universal (arm64 + x86_64), macOS 11+, signed ad hoc.
#   sh native/striso_audio/build_macos.sh [OUT_DIR] [--selftest]
# OUT_DIR defaults to native/striso_audio/build/macos (where the app and the tests look in
# development; tool/package.sh passes the app bundle's Contents/Frameworks, which gets the shipped
# library only). --selftest also puts striso_audio_check next to them and runs the self-test
# (ioquay's null backend: no real device).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
OUT="$HERE/build/macos"
SELFTEST=0
for a in "$@"; do
  case "$a" in
    --selftest) SELFTEST=1 ;;
    *) OUT="$a" ;;
  esac
done
BUILD="$HERE/build/macos-cmake"
cmake -S "$HERE" -B "$BUILD" -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES="arm64;x86_64" -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 > /dev/null
if [ "$SELFTEST" = 1 ] || [ "$OUT" = "$HERE/build/macos" ]; then
  cmake --build "$BUILD" -j "${JOBS:-4}" --target striso_audio striso_audio_testing striso_audio_check
  libs="libstriso_audio.dylib libstriso_audio_testing.dylib"
else
  cmake --build "$BUILD" -j "${JOBS:-4}" --target striso_audio
  libs="libstriso_audio.dylib"
fi
mkdir -p "$OUT"
for l in $libs; do
  cp "$BUILD/$l" "$OUT/$l"
  codesign --force --sign - "$OUT/$l"
  echo "$l: $(lipo -archs "$OUT/$l")  $OUT/$l"
done

if [ "$SELFTEST" = 1 ]; then
  cp "$BUILD/striso_audio_check" "$OUT/striso_audio_check"
  install_name_tool -add_rpath "$OUT" "$OUT/striso_audio_check" 2> /dev/null || true
  codesign --force --sign - "$OUT/striso_audio_check"
  scratch=$(mktemp -d)
  "$OUT/striso_audio_check" --selftest "$scratch"
  rm -rf "$scratch"
fi
