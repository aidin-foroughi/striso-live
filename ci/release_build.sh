#!/usr/bin/env bash
# Jobs "windows" and "macos" of .github/workflows/release.yml: the version (a tag v* must match
# pubspec.yaml), the tests (with the firmware tools' config reference test when their
# requirements install), the release build, the smoke run, the packages in dist/ (Windows: the
# portable zip and the Inno Setup installer; macOS: zip and dmg) and their fixed-name copies.
# Prints "version=<v>" last (the workflow's output). STRISO_SMOKE_NO_AUDIO=1: as in ci/flutter.sh.
# Usage: ci/release_build.sh
. "$(dirname "$0")/lib.sh"
need git flutter dart cmake python
case "$os" in windows) need pwsh ;; macos) need curl lipo make clang ;; *) echo "ci/release_build.sh: Windows or macOS" >&2; exit 2 ;; esac
v=$(sed -n 's/^version: *\([0-9][0-9.]*\).*/\1/p' pubspec.yaml)
[ -n "$v" ] || { echo "ci: no version in pubspec.yaml" >&2; exit 1; }
if [ "${GITHUB_REF_TYPE:-}" = tag ] && [ "${GITHUB_REF_NAME:-}" != "v$v" ]; then
  echo "ci: tag $GITHUB_REF_NAME does not match pubspec.yaml version $v (expected v$v)" >&2
  exit 1
fi
firmware_source main
t="${STRISO_FW_DIR:-$tmp/none}/tools"
if [ -f "$t/requirements.txt" ]; then
  python -m venv "$t/.venv"
  if [ "$os" = windows ]; then py="$t/.venv/Scripts/python.exe"; else py="$t/.venv/bin/python"; fi
  "$py" -m pip install --quiet -r "$t/requirements.txt"
else
  echo "no $t/requirements.txt: the config reference test will skip"
fi
flutter pub get
for p in packages/*/; do (cd "$p" && dart pub get); done
(cd packages/striso_core && dart test)
if [ "$os" = windows ]; then
  cmake -S packages/striso_audio/native -B build/striso_audio
  cmake --build build/striso_audio --config Release
  build/striso_audio/Release/striso_audio_check.exe --selftest "$tmp"
else
  sh packages/striso_audio/native/build_macos.sh --selftest
fi
(cd packages/striso_audio && dart test)
flutter analyze
(cd packages/striso_usb && dart analyze)
(cd packages/striso_audio && dart analyze)
flutter test
if [ "$os" = windows ]; then
  flutter build windows --release
  smoke=()
  [ "${STRISO_SMOKE_NO_AUDIO:-0}" = 1 ] && smoke=(-NoAudio)
  pwsh -NoProfile -File tool/smoke_windows.ps1 -AppHome "$(cygpath -w "$tmp/striso-live-smoke")" "${smoke[@]}"
  pwsh -NoProfile -File tool/package_windows.ps1
  inno="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
  [ -x "$inno" ] || { echo "ci: no Inno Setup 6 (ISCC.exe): choco install innosetup" >&2; exit 127; }
  "$inno" "/DAppVersion=$v" 'tool\installer.iss'
  cp "dist/StrisoLive-$v-windows-x64.zip" dist/StrisoLive-windows-x64.zip
  files=("StrisoLive-$v-windows-x64.zip" "StrisoLive-$v-windows-setup.exe" StrisoLive-windows-x64.zip)
else
  ci/libusb_macos.sh "$tmp/libusb"
  if ! xcodebuild -version > /dev/null 2>&1; then
    echo "ci: flutter build macos needs Xcode (xcodebuild), not only the Command Line Tools" >&2
    # on GitHub a failure; elsewhere (ci/local.sh) the job ends SKIPPED: this Mac cannot build it
    if [ -n "${GITHUB_ACTIONS:-}" ]; then exit 127; else exit 77; fi
  fi
  flutter build macos --release
  sh tool/package_macos.sh "$tmp/libusb/lib/libusb-1.0.0.dylib"
  # the smoke run: not yet proven on a macOS runner, so it does not fail the job
  (
    export STRISO_LIVE_HOME="$tmp/striso-live-smoke"
    "build/macos/Build/Products/Release/Striso Live.app/Contents/MacOS/Striso Live" --smoke=5 --no-usb --virtual &
    pid=$!
    for _ in $(seq 60); do kill -0 "$pid" 2> /dev/null || break; sleep 1; done
    if kill -0 "$pid" 2> /dev/null; then kill "$pid"; echo "smoke run did not quit"; exit 1; fi
    wait "$pid"
    grep 'smoke: ok' "$STRISO_LIVE_HOME/logs/striso-live.log"
  ) || echo "::warning::the macOS smoke run failed (it does not block the release yet)"
  cp "dist/StrisoLive-$v-macos.zip" dist/StrisoLive-macos.zip
  files=("StrisoLive-$v-macos.zip" "StrisoLive-$v-macos.dmg" StrisoLive-macos.zip)
fi
ls -l dist
for f in "${files[@]}"; do [ -s "dist/$f" ] || { echo "ci: missing dist/$f" >&2; exit 1; }; done
echo "version=$v"
if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "version=$v" >> "$GITHUB_OUTPUT"; fi
