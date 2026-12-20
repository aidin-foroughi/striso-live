#!/usr/bin/env bash
# Striso Live as people get it: its bundle (the app, the native audio library beside it, the
# third-party notices) and the bundle's archives and installer, from the Rust build (target/release,
# macOS target/universal: ci/app.sh), the native library's (build/striso_audio, macOS
# native/striso_audio/build_macos.sh) and the notices (target/THIRD-PARTY-NOTICES.txt:
# tool/notices.sh).
#   windows-x64      build/app/Striso Live/: StrisoLive.exe, striso_audio.dll, the Windows MIDI
#                    Services SDK's DLL and .pri (MIDI 2.0), the Microsoft C++ runtime app-local
#                    (msvcp140, msvcp140_atomic_wait, vcruntime140, vcruntime140_1: a virtual
#                    Striso library needs them on a PC without the Redistributable), README.md,
#                    THIRD-PARTY-NOTICES.txt
#                    -> dist/StrisoLive-<version>-windows-x64.zip (unzip anywhere, run StrisoLive.exe)
#                       and .msi (WiX 5: per user, no administrator; tool/installer.wxs)
#   macos-universal  build/app/Striso Live.app: Contents/MacOS/Striso Live, Contents/Frameworks/
#                    libstriso_audio.dylib, Contents/Resources/StrisoLive.icns and the notices;
#                    every binary arm64 + x86_64 (checked); signed with the hardened runtime and the
#                    entitlements (USB, audio input, Virtual's library: tool/StrisoLive.entitlements)
#                    -> dist/StrisoLive-<version>-macos.zip and .dmg
#   linux-x64        build/app/striso-live/: StrisoLive, libstriso_audio.so, README.md, the notices
#                    -> dist/StrisoLive-<version>-linux-x64.tar.gz
# Signing (tool/sign.sh): with SIGNING=true, Authenticode (the binaries, then the .msi) and
# Developer ID (the bundle, then the .dmg, notarized, both stapled); else macOS ad hoc.
# The app finds the audio library beside it (macOS: ../Frameworks).
# Usage: tool/package.sh <platform> [app]   app: the executable (default target/release/StrisoLive(.exe),
#        macOS target/universal/StrisoLive). Prints the archives' paths (from the repository's root).
set -euo pipefail
platform="$1"
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
version="$(sed -n 's/^version = "\([0-9.]*\)".*/\1/p' Cargo.toml | head -1)"
[ -n "$version" ] || { echo "package.sh: no version in Cargo.toml" >&2; exit 1; }
out="$root/build/app"
notices="$root/target/THIRD-PARTY-NOTICES.txt"
[ -s "$notices" ] || { echo "package.sh: no $notices (tool/notices.sh makes it)" >&2; exit 1; }
sign="$root/tool/sign.sh"
"$sign" check >&2
mkdir -p "$out" dist
py="$(command -v python3 || command -v python)"
# WiX 5.0.2 (MS-RL; WiX 6 and later carry the Open Source Maintenance Fee), the NuGet package pinned
# (version, sha256), in ~/.cache/striso-live-tools; it runs on .NET 6 or later
wix() {
  local v=5.0.2 sum=f30ef0c74e2a986126539c5780be93ac24e8136eaf723b1937b26272703ae173 d t got
  d="${XDG_CACHE_HOME:-$HOME/.cache}/striso-live-tools/wix-$v"
  if [ ! -x "$d/tools/net6.0/any/wix.exe" ]; then
    t="$(mktemp -d)"
    curl -fsSL --retry 3 -o "$t/wix.zip" "https://api.nuget.org/v3-flatcontainer/wix/$v/wix.$v.nupkg"
    got="$(sha256sum "$t/wix.zip" | cut -d' ' -f1)"
    [ "$got" = "$sum" ] || { echo "package.sh: WiX $v: sha256 $got, expected $sum" >&2; exit 1; }
    "$py" -I -m zipfile -e "$t/wix.zip" "$t/x" # (no unzip on GitHub's Windows runners)
    mkdir -p "$(dirname "$d")" && rm -rf "$d" && mv "$t/x" "$d" && rm -rf "$t"
  fi
  echo "$d/tools/net6.0/any/wix.exe"
}
case "$platform" in
windows-x64)
  app="${2:-target/release/StrisoLive.exe}"
  lib="build/striso_audio/Release"
  b="$out/Striso Live"
  rm -rf "$b"
  mkdir -p "$b"
  cp "$app" "$b/StrisoLive.exe"
  cp "$lib/striso_audio.dll" "$b/"
  for f in Windows.Devices.Midi2.dll Windows.Devices.Midi2.pri; do [ ! -f "$lib/$f" ] || cp "$lib/$f" "$b/"; done
  # the C++ runtime, from this machine's Visual Studio (its Microsoft.VC14x.CRT redistributable)
  vswhere="/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe"
  [ -x "$vswhere" ] || { echo "package.sh: no vswhere.exe (Visual Studio's C++ tools are needed)" >&2; exit 1; }
  for dll in msvcp140.dll msvcp140_atomic_wait.dll vcruntime140.dll vcruntime140_1.dll; do
    # (every Visual Studio installed: Build Tools often come without the redistributable)
    f="$("$vswhere" -all -products '*' -find "VC/Redist/MSVC/*/x64/Microsoft.VC14*.CRT/$dll" | tr -d '\r' | sort | tail -1)"
    [ -n "$f" ] || { echo "package.sh: the C++ runtime's $dll was not found (Visual Studio's redistributable)" >&2; exit 1; }
    cp "$(cygpath -u "$f")" "$b/"
  done
  cp README.md "$notices" "$b/"
  "$sign" windows "$b/StrisoLive.exe" "$b/striso_audio.dll" >&2
  z="dist/StrisoLive-$version-windows-x64.zip"
  rm -f "$z"
  "$py" -I -c 'import shutil, sys; shutil.make_archive(sys.argv[1][:-4], "zip", sys.argv[2], sys.argv[3])' "$root/$z" "$out" "Striso Live"
  m="dist/StrisoLive-$version-windows-x64.msi"
  rm -f "$m"
  "$(wix)" build -nologo -arch x64 -d "Version=$version" -d "Bundle=$(cygpath -w "$b")" \
    -d "Icon=$(cygpath -w "$root/assets/icon/StrisoLive.ico")" -o "$(cygpath -w "$root/$m")" \
    "$(cygpath -w "$root/tool/installer.wxs")" >&2
  rm -f "${m%.msi}.wixpdb"
  "$sign" windows "$m" >&2
  echo "$z"
  echo "$m"
  ;;
macos-universal)
  app="${2:-target/universal/StrisoLive}"
  b="$out/Striso Live.app"
  rm -rf "$b"
  mkdir -p "$b/Contents/MacOS" "$b/Contents/Frameworks" "$b/Contents/Resources"
  cp "$app" "$b/Contents/MacOS/Striso Live"
  sh native/striso_audio/build_macos.sh "$b/Contents/Frameworks" >&2
  # the icon: every size iconutil wants, from the 1024 px one
  set_dir="$(mktemp -d)/StrisoLive.iconset"
  mkdir -p "$set_dir"
  for s in 16 32 128 256 512; do
    sips -z $s $s assets/icon/StrisoLive.png --out "$set_dir/icon_${s}x${s}.png" > /dev/null
    sips -z $((2 * s)) $((2 * s)) assets/icon/StrisoLive.png --out "$set_dir/icon_${s}x${s}@2x.png" > /dev/null
  done
  iconutil -c icns "$set_dir" -o "$b/Contents/Resources/StrisoLive.icns"
  cp "$notices" "$b/Contents/Resources/"
  rm -rf "$(dirname "$set_dir")"
  cat > "$b/Contents/Info.plist" << END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key><string>en</string>
	<key>CFBundleExecutable</key><string>Striso Live</string>
	<key>CFBundleIconFile</key><string>StrisoLive</string>
	<key>CFBundleIdentifier</key><string>org.striso.strisoLive</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleName</key><string>Striso Live</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$version</string>
	<key>CFBundleVersion</key><string>$version</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.music</string>
	<key>LSMinimumSystemVersion</key><string>11.0</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSMicrophoneUsageDescription</key><string>Striso Live plays and records the Striso's USB audio.</string>
	<key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
END
  bad=0
  for f in "$b/Contents/MacOS/Striso Live" "$b/Contents/Frameworks/libstriso_audio.dylib"; do
    archs="$(lipo -archs "$f" 2> /dev/null || echo missing)"
    echo "$archs  ${f#"$b/"}" >&2
    case " $archs " in *" arm64 "*) ;; *) bad=1 ;; esac
    case " $archs " in *" x86_64 "*) ;; *) bad=1 ;; esac
  done
  [ "$bad" = 0 ] || { echo "package.sh: not universal (arm64 + x86_64): see above" >&2; exit 1; }
  "$sign" macos-bundle "$b" "$root/tool/StrisoLive.entitlements" >&2
  # the disk image: the app and a link to /Applications (signed, notarized and stapled with
  # SIGNING=true, and the app stapled with it), then the zip of the app as it is now
  zip="dist/StrisoLive-$version-macos.zip"
  dmg="dist/StrisoLive-$version-macos.dmg"
  rm -f "$zip" "$dmg"
  stage="$(mktemp -d)"
  ditto "$b" "$stage/Striso Live.app"
  ln -s /Applications "$stage/Applications"
  # hdiutil on CI runners now and then fails with "Resource busy": again, up to 4 times
  n=0
  until hdiutil create -quiet -volname "Striso Live" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"; do
    n=$((n + 1))
    [ "$n" -lt 4 ] || { echo "package.sh: hdiutil create failed" >&2; exit 1; }
    sleep 5
  done
  rm -rf "$stage"
  hdiutil verify -quiet "$dmg"
  "$sign" macos-file "$root/$dmg" >&2
  "$sign" notarize "$root/$dmg" "$b" >&2
  ditto -c -k --sequesterRsrc --keepParent "$b" "$zip"
  echo "$zip"
  echo "$dmg"
  ;;
linux-x64)
  app="${2:-target/release/StrisoLive}"
  b="$out/striso-live"
  rm -rf "$b"
  mkdir -p "$b"
  cp "$app" "$b/StrisoLive"
  cp build/striso_audio/libstriso_audio.so "$b/"
  cp README.md "$notices" "$b/"
  z="dist/StrisoLive-$version-linux-x64.tar.gz"
  rm -f "$z"
  tar -czf "$z" -C "$out" striso-live
  echo "$z"
  ;;
*)
  echo "package.sh: no platform $platform (windows-x64, macos-universal, linux-x64)" >&2
  exit 2
  ;;
esac
