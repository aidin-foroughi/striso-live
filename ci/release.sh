#!/usr/bin/env bash
# Job "release" of .github/workflows/release.yml (a tag v*): the notes (the version's section of
# CHANGELOG.md), the checksums of dist/ (the windows and macos jobs' files), the GitHub release
# (its assets replaced when it exists).
# Usage: GH_TOKEN=... GH_REPO=<owner/repo> ci/release.sh <tag> <version>
. "$(dirname "$0")/lib.sh"
tag="${1:?usage: ci/release.sh <tag> <version>}" version="${2:?usage: ci/release.sh <tag> <version>}"
need gh sha256sum awk
awk -v v="$version" '/^## /{p = ($2 == v); next} p' CHANGELOG.md > "$tmp/notes.md" || true
echo "notes: $(wc -l < "$tmp/notes.md") lines"
(
  cd dist
  for f in StrisoLive-windows-x64.zip StrisoLive-macos.zip; do sha256sum "$f" > "$f.sha256"; done
  sha256sum StrisoLive-* | grep -v '\.sha256$' > SHA256SUMS.txt
  cat SHA256SUMS.txt
  ls -l
)
if gh release view "$tag" > /dev/null 2>&1; then
  echo "release $tag exists: replacing its assets"
  gh release upload "$tag" dist/* --clobber
elif [ -s "$tmp/notes.md" ]; then
  gh release create "$tag" dist/* --verify-tag --title "Striso Live $version" --notes-file "$tmp/notes.md"
else
  gh release create "$tag" dist/* --verify-tag --title "Striso Live $version" --generate-notes
fi
