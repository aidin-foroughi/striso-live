#!/usr/bin/env bash
# Job "app" of .github/workflows/striso-live.yml (Windows x64, macOS universal, Linux x64): Striso
# Live in Rust on GPUI.
#   1. The native audio library (native/striso_audio: C on ioquay) and its self-test (ioquay's null
#      backend: no device is opened).
#   2. The Rust (the pinned toolchain of rust-toolchain.toml): rustfmt, clippy, the tests: live-gen's
#      (the tokens and icons are current); striso-proto's (the protocol, with the firmware's
#      transcripts and the recorded fixtures); striso-usb's (no device); striso-audio's (the native
#      library on its null backend); striso-bench's; the app's (the session machine and the
#      controller on fake time; the screens drawn by the OS's own renderer against their goldens).
#      The tests on the virtual board are the job "virtual"'s (ci/virtual.sh).
#   3. The bench's simulation (no hardware).
#   4. The app built (macOS: arm64 and x86_64, joined), bundled and archived (tool/package.sh:
#      dist/StrisoLive-<version>-*), then a smoke run of the bundle: no USB, no window (--hidden),
#      Virtual asked for (none installed: it says so and goes on); on a PC someone uses the audio
#      library is not loaded (--no-audio), on GitHub's runners it must load from beside the app.
# Outputs: target/screens/<os>/, dist/.
# Usage: ci/app.sh        JOBS: the build's parallel jobs (default: the CPU count)
. "$(dirname "$0")/lib.sh"
root="$PWD"
case "$os" in
windows)
  need cmake git python cargo rustup pwsh cygpath
  platform=windows-x64
  audio_lib="$root/build/striso_audio/Release/striso_audio.dll"
  exe="build/app/Striso Live/StrisoLive.exe"
  ;;
macos)
  export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
  need git python3 cargo rustup clang lipo ditto codesign sips iconutil hdiutil
  platform=macos-universal
  audio_lib="$root/native/striso_audio/build/macos/libstriso_audio.dylib"
  exe="build/app/Striso Live.app/Contents/MacOS/Striso Live"
  export MACOSX_DEPLOYMENT_TARGET=11.0
  ;;
*)
  need cmake ninja clang git python3 cargo rustup pkg-config
  platform=linux-x64
  audio_lib="$root/build/striso_audio/libstriso_audio.so"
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
export STRISO_AUDIO_LIB="$audio_lib"
echo "::endgroup::"

rustup toolchain install # (the pinned one, rust-toolchain.toml)
cargo --version
firmware_source main
echo "::group::rustfmt, clippy"
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -j "$jobs" -- -D warnings
echo "::endgroup::"
echo "::group::tests"
cargo test --workspace --release --locked -j "$jobs"
echo "::endgroup::"

echo "::group::the bench's simulation"
cargo run --release --locked -j "$jobs" -p striso-bench --bin striso_bench -- all --sim --n 20 --seconds 3 --minutes 0.05 \
  --out-seconds 0.5 --json "$tmp/bench-sim.json" > /dev/null
test -s "$tmp/bench-sim.json"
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
tool/package.sh "$platform"
echo "::endgroup::"

echo "::group::smoke run of the bundle (no USB, no window; no audio device here: --no-audio)"
home="$tmp/striso-live-smoke"
rm -rf "$home"
# on a PC someone uses the audio library is not even loaded (--no-audio: its devices are never
# touched); on GitHub's runners it is, and must load from beside the app
smoke=(--no-usb --hidden --virtual --smoke=3)
[ -n "${GITHUB_ACTIONS:-}" ] || smoke+=(--no-audio)
STRISO_LIVE_HOME="$home" "$exe" "${smoke[@]}"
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
