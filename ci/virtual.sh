#!/usr/bin/env bash
# Job "virtual" of .github/workflows/virtual-board.yml: the app's tests on the virtual board
# (striso_virtual), the firmware built for this PC. The zip for this platform comes from the
# firmware main's latest green CI run (artifact virtual-<platform>: the firmware the app is
# developed against), or with FIRMWARE_TAG from that release (checked against its SHA256SUMS); its
# C API must be the one packages/striso_virtual wants. Then packages/striso_virtual (dart test) and
# test/virtual_board_test.dart (flutter test), with the firmware source at the zip's commit.
# Needs gh signed in (GH_TOKEN on GitHub).
# Usage: [FIRMWARE_TAG=<tag>] ci/virtual.sh
. "$(dirname "$0")/lib.sh"
need gh jq git flutter dart
case "$os" in
windows) platform=windows-x64; need cygpath ;;
macos) platform=macos-universal; need unzip ;;
*) echo "ci/virtual.sh: Windows or macOS" >&2; exit 2 ;;
esac
dir="$tmp/striso_virtual"
rm -rf "$dir" && mkdir -p "$dir"
(
  cd "$dir"
  if [ -n "${FIRMWARE_TAG:-}" ]; then
    zip="striso_virtual-$FIRMWARE_TAG-$platform.zip"
    gh release download "$FIRMWARE_TAG" --repo "$FIRMWARE_REPO" --pattern "$zip" --pattern SHA256SUMS
    # Git Bash has sha256sum, macOS shasum (and lately sha256sum)
    if command -v sha256sum > /dev/null; then sum=(sha256sum); else need shasum; sum=(shasum -a 256); fi
    grep "  $zip\$" SHA256SUMS | "${sum[@]}" -c -
  else
    run="$(gh run list --repo "$FIRMWARE_REPO" --workflow firmware.yml --branch main --event push \
      --status success --limit 1 --json databaseId --jq '.[0].databaseId // empty')"
    [ -n "$run" ] || { echo "ci: $FIRMWARE_REPO has no green firmware run on main" >&2; exit 1; }
    echo "firmware run $run"
    gh run download "$run" --repo "$FIRMWARE_REPO" --name "virtual-$platform"
  fi
  zip="$(echo striso_virtual-*-"$platform".zip)"
  [ -f "$zip" ] || { echo "ci: no striso_virtual-*-$platform.zip" >&2; exit 1; }
  # Windows: its own tar (bsdtar) reads a zip; Git Bash has no unzip
  if [ "$os" = windows ]; then "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$zip"; else unzip -q "$zip"; fi
)
manifest="$(echo "$dir"/striso_virtual-*-"$platform"/manifest.json)"
cat "$manifest"
want="$(sed -n 's/^const svApiVersion = \([0-9]*\);/\1/p' packages/striso_virtual/lib/src/bindings.dart)"
got="$(jq -r .api_version "$manifest")"
[ "$got" = "$want" ] || { echo "ci: the firmware's striso_virtual has C API $got, packages/striso_virtual wants $want" >&2; exit 1; }
lib="$(dirname "$manifest")/$(jq -r .library "$manifest")"
if [ "$os" = windows ]; then lib="$(cygpath -m "$lib")"; fi
export STRISO_VIRTUAL_LIB="$lib"
firmware_source "$(jq -r .commit "$manifest")"
[ -n "${STRISO_FW_DIR:-}" ] || { echo "ci: no firmware source at the zip's commit" >&2; exit 1; }
(cd packages/striso_virtual && dart pub get && dart test)
flutter pub get
flutter test test/virtual_board_test.dart
