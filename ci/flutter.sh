#!/usr/bin/env bash
# Job "build" of .github/workflows/striso-live-flutter.yml, on Windows or macOS: the packages' and
# the app's tests (with the audio engine's native self-test, null backend), analyze, the release
# build, and on Windows the smoke run, the window check and the zip; on macOS libusb (universal),
# the app and its zip and dmg (dist/).
# STRISO_SMOKE_NO_AUDIO=1 (ci/local.sh on a PC someone uses): the smoke run without the audio
# library, so it never opens this machine's audio devices.
# Usage: ci/flutter.sh
. "$(dirname "$0")/lib.sh"
need git flutter dart cmake
case "$os" in windows) need pwsh ;; macos) need curl lipo make clang ;; *) echo "ci/flutter.sh: Windows or macOS" >&2; exit 2 ;; esac
firmware_source main
flutter pub get
for p in packages/*/; do (cd "$p" && dart pub get); done
(cd packages/striso_core && dart test -r expanded)
if [ "$os" = windows ]; then
  cmake -S packages/striso_audio/native -B build/striso_audio
  cmake --build build/striso_audio --config Release
  build/striso_audio/Release/striso_audio_check.exe --selftest "$tmp"
else
  sh packages/striso_audio/native/build_macos.sh --selftest
fi
(cd packages/striso_audio && dart test -r expanded)
(cd packages/striso_bench && dart test -r expanded)
(cd packages/striso_bench && dart run bin/striso_bench.dart all --sim --n 20 --seconds 3 --minutes 0.05 \
  --out-seconds 0.5 --json "$tmp/bench-sim.json" > /dev/null)
flutter analyze
(cd packages/striso_usb && dart analyze)
(cd packages/striso_audio && dart analyze)
(cd packages/striso_bench && dart analyze)
flutter test
if [ "$os" = windows ]; then
  flutter build windows --release
  smoke=()
  [ "${STRISO_SMOKE_NO_AUDIO:-0}" = 1 ] && smoke=(-NoAudio)
  pwsh -NoProfile -File tool/smoke_windows.ps1 -AppHome "$(cygpath -w "$tmp/striso-live-smoke")" "${smoke[@]}"
  pwsh -NoProfile -File tool/window_alive.ps1 -Seconds 20
  pwsh -NoProfile -File tool/package_windows.ps1
else
  ci/libusb_macos.sh "$tmp/libusb"
  if ! xcodebuild -version > /dev/null 2>&1; then
    echo "ci: flutter build macos needs Xcode (xcodebuild), not only the Command Line Tools" >&2
    # on GitHub a failure; elsewhere (ci/local.sh) the job ends SKIPPED: this Mac cannot build it
    if [ -n "${GITHUB_ACTIONS:-}" ]; then exit 127; else exit 77; fi
  fi
  flutter build macos --release
  sh tool/package_macos.sh "$tmp/libusb/lib/libusb-1.0.0.dylib"
fi
