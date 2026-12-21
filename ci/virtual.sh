#!/usr/bin/env bash
# Job "virtual" of .github/workflows/virtual-board.yml: the app's tests on the virtual board
# (striso_virtual), the firmware built for this PC. The zip for this platform comes from the
# firmware main's latest green CI run (artifact virtual-<platform>: the firmware the app is
# developed against), or with FIRMWARE_TAG from that release (checked against its SHA256SUMS); its
# C API must be the one crates/striso-virtual wants, and it must hold the factory store (the board's
# install of the engine modules: the boards the tests start run on copies of it; a board on empty
# slots, strisy alone, is a test of its own). Then the tests on it, with the firmware source
# at the zip's commit and the native audio library built (null backend: no device is opened):
# crates/striso-virtual's (the client, save, reset, audio) and the app's (its controller on Virtual
# and as the USB Striso; the screens on Virtual against their goldens).
# Needs gh signed in (GH_TOKEN on GitHub).
# Usage: [FIRMWARE_TAG=<tag> | FIRMWARE_COMMIT=<sha> | FIRMWARE_ZIP=<path>] ci/virtual.sh
#   FIRMWARE_ZIP: a striso_virtual zip on this machine (a firmware commit's local CI, before it is
#   pushed: the app checked against it first), its source fetched by its commit from
#   FIRMWARE_SOURCE (a local firmware repository that has the commit)
. "$(dirname "$0")/lib.sh"
need gh jq git cargo rustup cmake
case "$os" in
windows) platform=windows-x64; need cygpath ;;
macos) platform=macos-universal; need unzip ;;
*) echo "ci/virtual.sh: Windows or macOS" >&2; exit 2 ;;
esac
dir="$tmp/striso_virtual"
rm -rf "$dir" && mkdir -p "$dir"
(
  cd "$dir"
  if [ -n "${FIRMWARE_ZIP:-}" ]; then
    [ -f "$FIRMWARE_ZIP" ] || { echo "ci: no $FIRMWARE_ZIP" >&2; exit 1; }
    cp "$FIRMWARE_ZIP" .
  elif [ -n "${FIRMWARE_TAG:-}" ]; then
    zip="striso_virtual-$FIRMWARE_TAG-$platform.zip"
    gh release download "$FIRMWARE_TAG" --repo "$FIRMWARE_REPO" --pattern "$zip" --pattern SHA256SUMS
    # Git Bash has sha256sum, macOS shasum (and lately sha256sum)
    if command -v sha256sum > /dev/null; then sum=(sha256sum); else need shasum; sum=(shasum -a 256); fi
    grep "  $zip\$" SHA256SUMS | "${sum[@]}" -c -
  else
    # FIRMWARE_COMMIT: that commit's green run on main instead of the latest
    run="$(gh run list --repo "$FIRMWARE_REPO" --workflow firmware.yml --branch main --event push \
      --status success --limit 100 --json databaseId,headSha \
      --jq "[.[] | select(\"${FIRMWARE_COMMIT:-}\" == \"\" or (.headSha | startswith(\"${FIRMWARE_COMMIT:-}\")))][0].databaseId // empty")"
    [ -n "$run" ] || { echo "ci: $FIRMWARE_REPO has no green firmware run on main${FIRMWARE_COMMIT:+ for $FIRMWARE_COMMIT}" >&2; exit 1; }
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
want="$(sed -n 's/^pub const SV_API_VERSION: i32 = \([0-9]*\);/\1/p' crates/striso-virtual/src/bindings.rs)"
got="$(jq -r .api_version "$manifest")"
[ "$got" = "$want" ] || { echo "ci: the firmware's striso_virtual has C API $got, crates/striso-virtual wants $want" >&2; exit 1; }
[ "$(jq -r '.factory_store // {} | length' "$manifest")" -gt 0 ] ||
  { echo "ci: the firmware's striso_virtual zip has no factory store (manifest.json factory_store)" >&2; exit 1; }
lib="$(dirname "$manifest")/$(jq -r .library "$manifest")"
if [ "$os" = windows ]; then lib="$(cygpath -m "$lib")"; fi
export STRISO_VIRTUAL_LIB="$lib"
firmware_source "$(jq -r .commit "$manifest")"
[ -n "${STRISO_FW_DIR:-}" ] || { echo "ci: no firmware source at the zip's commit" >&2; exit 1; }
# the native audio library's test build (Virtual's sound tests play into its null backend)
case "$os" in
windows)
  cmake -S native/striso_audio -B build/striso_audio
  cmake --build build/striso_audio --config Release -j "$jobs"
  export STRISO_AUDIO_LIB="$PWD/build/striso_audio/Release/striso_audio_testing.dll"
  ;;
macos)
  sh native/striso_audio/build_macos.sh
  export STRISO_AUDIO_LIB="$PWD/native/striso_audio/build/macos/libstriso_audio_testing.dylib"
  ;;
esac
rustup toolchain install # (the pinned one, rust-toolchain.toml)
cargo test --locked -j "$jobs" -p striso-virtual
cargo test --locked -j "$jobs" -p striso-live
echo "::group::the examples on the virtual board"
run_example striso-virtual virtual_board
echo "::endgroup::"
