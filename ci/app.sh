#!/usr/bin/env bash
# Job "app" of .github/workflows/striso-live.yml (Windows x64, macOS universal, Linux x64): Striso
# Live in Rust on GPUI.
#   1. The native audio library (native/striso_audio: C on ioquay; the tests run on its test build,
#      striso_audio_testing: STRISO_AUDIO_LIB) and its self-test (ioquay's null backend: no device
#      is opened).
#   2. The Rust (the pinned toolchain of rust-toolchain.toml): rustfmt, clippy, the tests: live-gen's
#      (the tokens are current); striso-proto's (the protocol, with the firmware's
#      transcripts and the recorded fixtures); striso-usb's (no device); striso-audio's (the native
#      library on its null backend); striso-bench's; the app's (the session machine and the
#      controller on fake time; the screens drawn by the OS's own renderer against their goldens).
#      The tests on the virtual board are the job "virtual"'s (ci/virtual.sh).
#   3. The bench's simulation (no hardware).
#   4. The third-party licences (tool/notices.sh: cargo-about over Cargo.lock): every crate's
#      licence known and accepted (tool/licences/about.toml), the notices for the bundle.
#   5. The app built (macOS: arm64 and x86_64, joined), bundled, archived and its installer made
#      (tool/package.sh: dist/StrisoLive-<version>-*: Windows .zip and .msi, macOS .zip and .dmg,
#      Linux .tar.gz; signed with SIGNING=true: tool/sign.sh); the installer opened as the OS
#      would (Windows: the .msi's administrative install; macOS: the .dmg attached, the app's
#      signature checked) and its files against the bundle's; then a smoke run of the bundle: no
#      USB, no window (--hidden), Virtual asked for (none installed: it says so and goes on); on a
#      PC someone uses the audio library is not loaded (--no-audio), on GitHub's runners it must
#      load from beside the app.
# Outputs: target/screens/<os>/, dist/.
# Usage: ci/app.sh        JOBS: the build's parallel jobs (default: the CPU count)
. "$(dirname "$0")/lib.sh"
root="$PWD"
case "$os" in
windows)
  need cmake git python cargo rustup pwsh cygpath curl msiexec
  platform=windows-x64
  audio_lib="$root/build/striso_audio/Release/striso_audio_testing.dll"
  exe="build/app/Striso Live/StrisoLive.exe"
  ;;
macos)
  export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
  need cmake git python3 cargo rustup clang lipo ditto codesign sips iconutil hdiutil curl file
  platform=macos-universal
  audio_lib="$root/native/striso_audio/build/macos/libstriso_audio_testing.dylib"
  exe="build/app/Striso Live.app/Contents/MacOS/Striso Live"
  export MACOSX_DEPLOYMENT_TARGET=11.0
  ;;
*)
  need cmake ninja clang git python3 cargo rustup pkg-config curl
  common_check # (once, on Linux: the ci/ files shared with the other repositories, ioquay's)
  platform=linux-x64
  audio_lib="$root/build/striso_audio/libstriso_audio_testing.so"
  exe="build/app/striso-live/StrisoLive"
  ;;
esac
cmake --version 2> /dev/null | sed -n 1p || true

echo "::group::the native audio library and its self-test (null backend)"
case "$os" in
windows)
  cmake -S native/striso_audio -B build/striso_audio
  cmake --build build/striso_audio --config Release -j "$jobs"
  build/striso_audio/Release/striso_audio_check.exe --selftest "$tmp"
  ;;
macos) sh native/striso_audio/build_macos.sh --selftest ;;
*)
  CC=clang CXX=clang++ cmake -S native/striso_audio -B build/striso_audio -G Ninja -DCMAKE_BUILD_TYPE=Release
  cmake --build build/striso_audio -j "$jobs"
  build/striso_audio/striso_audio_check --selftest "$tmp"
  ;;
esac
if [ "$os" != macos ]; then
  need ctest
  ctest --test-dir build/striso_audio -C Release --output-on-failure
fi
export STRISO_AUDIO_LIB="$audio_lib"
echo "::endgroup::"

rustup toolchain install # (the pinned one, rust-toolchain.toml)
cargo --version
firmware_source "$(cat ci/firmware.pin)"
echo "::group::rustfmt, clippy"
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -j "$jobs" -- -D warnings
echo "::endgroup::"
echo "::group::tests"
cargo test --workspace --locked -j "$jobs"
echo "::endgroup::"

echo "::group::the examples without a board"
run_example striso-proto parse_replies
echo "::endgroup::"

echo "::group::the bench's simulation"
cargo run --release --locked -j "$jobs" -p striso-bench --bin striso_bench -- all --sim --n 20 --seconds 3 --minutes 0.05 \
  --out-seconds 0.5 --json "$tmp/bench-sim.json" > /dev/null
test -s "$tmp/bench-sim.json"
echo "::endgroup::"

echo "::group::the third-party licences (cargo about: every crate's licence known and accepted)"
tool/notices.sh
echo "::endgroup::"

echo "::group::the app"
case "$platform" in
macos-universal)
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  for t in aarch64-apple-darwin x86_64-apple-darwin; do cargo build --release --locked -j "$jobs" -p striso-live --target "$t"; done
  mkdir -p target/universal
  lipo -create -output target/universal/StrisoLive target/aarch64-apple-darwin/release/StrisoLive target/x86_64-apple-darwin/release/StrisoLive
  ;;
*) cargo build --release --locked -j "$jobs" -p striso-live ;;
esac
made_out="$(tool/package.sh "$platform")" # (its archives, a line each; macOS' bash 3.2 has no mapfile)
made=()
while IFS= read -r l; do made+=("$l"); done <<< "$made_out"
ls -l "${made[@]}"
echo "::endgroup::"

# the files a bundle has, one relative path a line, sorted
files_of() { (cd "$1" && find . -type f | sort); }
case "$platform" in
windows-x64)
  echo "::group::the installer: the .msi's administrative install has the bundle's files"
  msi="$(printf '%s\n' "${made[@]}" | grep '\.msi$')"
  rm -rf "$tmp/msi"
  mkdir -p "$tmp/msi"
  MSYS_NO_PATHCONV=1 msiexec /a "$(cygpath -w "$root/$msi")" /qn TARGETDIR="$(cygpath -w "$tmp/msi")" /l*v "$(cygpath -w "$tmp/msi.log")" ||
    { tail -40 "$tmp/msi.log" >&2; exit 1; }
  diff <(files_of "build/app/Striso Live") <(files_of "$tmp/msi/PFiles64/Striso Live")
  echo "::endgroup::"
  ;;
macos-universal)
  echo "::group::the installer: the .dmg attached has the signed bundle"
  dmg="$(printf '%s\n' "${made[@]}" | grep '\.dmg$')"
  mnt="$(mktemp -d)"
  hdiutil attach -quiet -readonly -nobrowse -mountpoint "$mnt" "$dmg"
  ok=0
  codesign --verify --strict --deep "$mnt/Striso Live.app" && diff <(files_of "build/app/Striso Live.app") <(files_of "$mnt/Striso Live.app") &&
    [ "$(readlink "$mnt/Applications")" = /Applications ] && ok=1
  hdiutil detach -quiet "$mnt"
  [ "$ok" = 1 ] || { echo "the .dmg's app is not the bundle, or not signed" >&2; exit 1; }
  echo "::endgroup::"
  ;;
esac

echo "::group::smoke run of the bundle (no USB, no window; no audio device here: --no-audio)"
home="$tmp/striso-live-smoke"
rm -rf "$home"
# on a PC someone uses the audio library is not even loaded (--no-audio: its devices are never
# touched); on GitHub's runners it is, and must load from beside the app
smoke=(--no-usb --hidden --virtual --smoke=3)
[ -n "${GITHUB_ACTIONS:-}" ] || smoke+=(--no-audio)
STRISO_LIVE_HOME="$home" env -u STRISO_AUDIO_LIB "$exe" "${smoke[@]}"
cat "$home/logs/striso-live.log"
grep -q 'smoke: ok' "$home/logs/striso-live.log" || { echo "no 'smoke: ok' in the log: it quit early" >&2; exit 1; }
if [ -n "${GITHUB_ACTIONS:-}" ]; then
  grep -q 'audio: engine striso_audio' "$home/logs/striso-live.log" || { echo "the audio library did not load from beside the app" >&2; exit 1; }
fi
echo "::endgroup::"
if [ "$os" = windows ]; then
  echo "::group::the real window answers (off-screen: its frame, hit tests, resizes, WM_CLOSE)"
  pwsh -NoProfile -File tool/window_alive.ps1 -Exe "$(cygpath -w "$exe")" -Seconds 20
  echo "::endgroup::"
fi
ls -l dist
