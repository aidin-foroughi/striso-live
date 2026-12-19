#!/usr/bin/env bash
# Jobs "windows" and "macos" of .github/workflows/release.yml: the version (a tag v* must match
# Cargo.toml), the firmware tools' requirements (the config reference test runs when they install),
# then the app job (ci/app.sh: the tests, the build, the bundle, its archives, a smoke run), and on
# Windows the Inno Setup installer; the fixed-name copies of the zips. Prints "version=<v>" last
# (the workflow's output).
# Usage: ci/release_build.sh
. "$(dirname "$0")/lib.sh"
need git python
case "$os" in windows) need pwsh ;; macos) ;; *) echo "ci/release_build.sh: Windows or macOS" >&2; exit 2 ;; esac
v="$(sed -n 's/^version = "\([0-9.]*\)".*/\1/p' Cargo.toml | head -1)"
[ -n "$v" ] || { echo "ci: no version in Cargo.toml" >&2; exit 1; }
if [ "${GITHUB_REF_TYPE:-}" = tag ] && [ "${GITHUB_REF_NAME:-}" != "v$v" ]; then
  echo "ci: tag $GITHUB_REF_NAME does not match Cargo.toml's version $v (expected v$v)" >&2
  exit 1
fi
firmware_source main
t="${STRISO_FW_DIR:-$tmp/none}/tools"
if [ -f "$t/requirements.txt" ]; then
  python -m venv "$t/.venv"
  if [ "$os" = windows ]; then py="$t/.venv/Scripts/python.exe"; else py="$t/.venv/bin/python"; fi
  "$py" -m pip install --quiet -r "$t/requirements.txt"
  export STRISO_FW_PYTHON="$py"
else
  echo "no $t/requirements.txt: the config reference test will skip"
fi
ci/app.sh
if [ "$os" = windows ]; then
  inno="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
  [ -x "$inno" ] || { echo "ci: no Inno Setup 6 (ISCC.exe): choco install innosetup" >&2; exit 127; }
  "$inno" "/DAppVersion=$v" 'tool\installer.iss'
  cp "dist/StrisoLive-$v-windows-x64.zip" dist/StrisoLive-windows-x64.zip
  files=("StrisoLive-$v-windows-x64.zip" "StrisoLive-$v-windows-setup.exe" StrisoLive-windows-x64.zip)
else
  cp "dist/StrisoLive-$v-macos.zip" dist/StrisoLive-macos.zip
  files=("StrisoLive-$v-macos.zip" "StrisoLive-$v-macos.dmg" StrisoLive-macos.zip)
fi
ls -l dist
for f in "${files[@]}"; do [ -s "dist/$f" ] || { echo "ci: missing dist/$f" >&2; exit 1; }; done
echo "version=$v"
if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "version=$v" >> "$GITHUB_OUTPUT"; fi
