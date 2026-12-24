#!/bin/bash
set -euo pipefail

settings="${RUSTLE_RELEASE_SETTINGS:-$(dirname "$0")/release.toml}"
feed_entries=20
feed_bytes=1048576
entry_bytes=20000

fail() {
  printf 'rustle-release: %s\n' "$1" >&2
  exit 1
}

has_windows() {
  local excluded
  excluded="$(sed -n 's/^without_windows = "\(.*\)"$/\1/p' "$settings")"
  [ "$(grep -c '^without_windows = "' "$settings")" = 1 ] || fail "$settings needs one without_windows"
  if [ -n "$excluded" ]; then
    [[ "$excluded" =~ ^[0-9]+\.[0-9]+\.[1-9][0-9]*$ ]] ||
      fail "without_windows may only name a macOS hotfix such as 0.6.1, not $excluded"
  fi
  if [ "$1" = "$excluded" ]; then echo false; else echo true; fi
}

check_feed() {
  local version="$1" releases="$2" notes="$3" size
  if [[ "$version" == *-* ]]; then
    jq -e --argjson last "$((feed_entries - 1))" '
      map(select(.draft | not))
      | [(map(.prerelease | not) | index(true)), (map([.assets[].name | endswith(".dmg")] | any) | index(true))]
      | all(. == null or . < $last)' "$releases" > /dev/null ||
      fail "this pre-release would push the newest stable release, or the newest one for macOS, out of the $feed_entries releases that installed copies read"
  fi
  size="$(jq --argjson count "$feed_entries" '.[:$count] | tojson | utf8bytelength' "$releases")"
  size="$((size + $(wc -c < "$notes") + entry_bytes))"
  [ "$size" -le "$feed_bytes" ] || fail "the list of releases would take $size bytes and installed copies read $feed_bytes"
}

gather() {
  local version="$1" source="$2" releases="$3" output="$4" windows file
  local dmg="Rustle-$version-arm64.dmg" base="Rustle-$version-windows-x64" files=()
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || fail "$version is not a version"
  windows="$(has_windows "$version")"
  if [[ "$version" != *-alpha.* ]]; then
    files+=("$dmg" "$dmg.sha256")
  fi
  if [ "$windows" = true ]; then
    files+=("$base.zip" "$base.zip.p7s" "$base-setup.exe" "$base-setup.exe.p7s")
  fi
  check_feed "$version" "$releases" "$source/RELEASE_NOTES.md"
  mkdir "$output" "$output/files"
  for file in "${files[@]}"; do
    [ -s "$source/$file" ] && [ ! -L "$source/$file" ] || fail "$file is missing"
    cp "$source/$file" "$output/files/$file"
  done
  if [ -f "$output/files/$dmg.sha256" ]; then
    (cd "$output/files" && shasum -a 256 -c "$dmg.sha256" > /dev/null) || fail "the checksum of $dmg does not match"
  fi
  cp "$source/RELEASE_NOTES.md" "$output/RELEASE_NOTES.md"
  (cd "$output/files" && shasum -a 256 -- *) > "$output/SHA256SUMS"
  cat "$output/SHA256SUMS"
}

case "${1:-}:$#" in
  has-windows:2) has_windows "$2" ;;
  gather:5) gather "$2" "$3" "$4" "$5" ;;
  *) fail "usage: release.sh has-windows <version> | gather <version> <folder> <releases.json> <output>" ;;
esac
