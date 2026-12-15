#!/bin/sh
# Render this template with the release archive and manifest identities.
set -eu
umask 077
LC_ALL=C
export LC_ALL

version='@DECFIT_VERSION@'
prefix=${HOME:+$HOME/.local/decfit}
archive=
replace=false

fail() { printf '%s\n' "$1" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || fail "Required system command is missing: $1"; }
usage() {
  cat <<'USAGE'
Usage: sh INSTALLER [--prefix ABSOLUTE_PATH] [--archive FILE] [--replace]

Install the fixed DecFit CLI in $HOME/.local/decfit by default.
Use --archive to install from the complete local archive without a download.
Use --replace to replace or repair an existing DecFit CLI store. The existing
manager installs the new CLI and keeps prior generations and model caches.
Run the command shown at the end to open DecFit.

macOS 14.0 is the Apple Silicon package build target. See the release notes
for tested systems. Linux x86-64 requires glibc 2.39, AVX2 and FMA.
USAGE
}
while [ "$#" -gt 0 ]; do
  case "$1" in
    --prefix) [ "$#" -ge 2 ] || fail 'Give an absolute path after --prefix.'; prefix=$2; shift 2 ;;
    --archive) [ "$#" -ge 2 ] && [ -n "$2" ] || fail 'Give a file path after --archive.'; archive=$2; shift 2 ;;
    --replace) replace=true; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; fail "Unknown option: $1" ;;
  esac
done
case "$prefix" in /*) ;; *) fail 'Use --prefix with an absolute path to a dedicated directory.' ;; esac
case "$prefix" in *[[:cntrl:]]*) fail 'The prefix contains control characters.' ;; esac
need sed
prefix=$(printf '%s\n' "$prefix" | sed 's#//*#/#g')
case "$prefix" in /|"${HOME:-}"|*/../*|*/..|*/./*|*/.|*/) fail 'Use a safe, dedicated prefix without dot components.' ;; esac

for utility in awk cat chmod cmp cp dirname find id ls mkdir mktemp rm rmdir sort stat tr uname wc; do
  need "$utility"
done
# Change these platform checks when a release changes the package build requirements.
case "$(uname -s):$(uname -m)" in
  Darwin:arm64)
    platform=macos-arm64
    url='@DECFIT_MACOS_URL@'
    archive_hash='@DECFIT_MACOS_SHA256@'
    manifest_hash='@DECFIT_MACOS_MANIFEST_SHA256@'
    temp_parent=/private/tmp
    os_version=$(/usr/bin/sw_vers -productVersion) || fail 'Cannot determine the macOS version.'
    printf '%s\n' "$os_version" | awk -F. '$1 ~ /^[0-9]+$/ && $1 >= 14 { ok=1 } END { exit !ok }' ||
      fail 'This package has a macOS 14.0 build target. Use macOS 14 or later on Apple Silicon.'
    hash_command() { /usr/bin/shasum -a 256; }
    need /usr/bin/shasum
    ;;
  Darwin:x86_64)
    if [ "$(/usr/sbin/sysctl -n sysctl.proc_translated 2>/dev/null || :)" = 1 ]; then
      fail 'This shell runs under Rosetta. Use an Apple Silicon terminal or run the installer with arch -arm64 /bin/sh.'
    fi
    fail 'This DecFit macOS package requires Apple Silicon.'
    ;;
  Linux:x86_64)
    platform=linux-x86_64
    url='@DECFIT_LINUX_URL@'
    archive_hash='@DECFIT_LINUX_SHA256@'
    manifest_hash='@DECFIT_LINUX_MANIFEST_SHA256@'
    temp_parent=/tmp
    need getconf
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || fail 'This package requires glibc 2.39 or later.'
    printf '%s\n' "$libc" | awk -F '[ .]+' '
      $1=="glibc" && $2 ~ /^[0-9]+$/ && $3 ~ /^[0-9]+$/ && ($2>2 || ($2==2 && $3>=39)) { ok=1 }
      END { exit !ok }
    ' || fail 'This package requires glibc 2.39 or later.'
    awk -F: '
      $1 ~ /^flags[[:space:]]*$/ {
        cpus++; if ($2 !~ /[[:space:]]avx2([[:space:]]|$)/ || $2 !~ /[[:space:]]fma([[:space:]]|$)/) exit 1
      }
      END { if (!cpus) exit 1 }
    ' /proc/cpuinfo || fail 'This package requires an x86-64 CPU with AVX2 and FMA.'
    hash_command() { /usr/bin/sha256sum; }
    need /usr/bin/sha256sum
    ;;
  *) fail 'DecFit shell installation supports Apple Silicon macOS and x86-64 Linux.' ;;
esac

valid_hash() {
  [ "${#1}" -eq 64 ] && case "$1" in *[!0-9a-f]*) false ;; *) true ;; esac
}
sha256() {
  digest=$(hash_command) || return 1
  printf '%s\n' "${digest%% *}"
}
case "$version" in ''|*[!A-Za-z0-9.+-]*) fail 'The installer has no valid release version.' ;; esac
valid_hash "$archive_hash" && valid_hash "$manifest_hash" || fail 'The installer has no valid release checksums.'

scratch=$(mktemp -d "$temp_parent/decfit-release.XXXXXXXX")
lock=
cleanup() {
  if [ -n "$lock" ]; then rmdir -- "$lock" || :; fi
  rm -rf -- "$scratch"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM
# The bundled manager locks store changes. This lock also covers the same-release check.
lock_id=$(printf '%s\n' "$prefix" | sha256)
lock_path=$temp_parent/decfit-release.$(id -u).$lock_id
mkdir -- "$lock_path" 2>/dev/null || fail 'Cannot lock the prefix. Check for another DecFit release install and try again.'
lock=$lock_path

plain_file() { [ -f "$1" ] && [ ! -L "$1" ]; }
verify_installed() (
  state=$prefix/.decfit-cli-state
  plain_file "$state" && IFS= read -r active < "$state" && valid_hash "$active" || return 1
  installed=$prefix/generations/$active
  manifest=$installed/SHA256SUMS
  plain_file "$manifest" || return 1
  cp -R -P -- "$manifest" "$scratch/installed-sums" || return 1
  plain_file "$scratch/installed-sums" && [ "$(sha256 < "$scratch/installed-sums")" = "$manifest_hash" ] || return 1
  # The fixed manifest authenticates the manager before it can check local state.
  manager_hash=$(awk '$2=="install.sh" { print $1 }' "$scratch/installed-sums")
  valid_hash "$manager_hash" || return 1
  cp -R -P -- "$installed/install.sh" "$scratch/installed-manager" || return 1
  plain_file "$scratch/installed-manager" && [ "$(sha256 < "$scratch/installed-manager")" = "$manager_hash" ] || return 1
  status=$(/bin/sh "$scratch/installed-manager" --prefix "$prefix" --status) || return 1
  active_line=$(printf '%s\n' "$status" | sed -n '1p')
  [ "$active_line" = "Active: $active" ] && [ "$(sha256 < "$manifest")" = "$manifest_hash" ] || return 1
  for file in bin/decfit install.sh uninstall-cli.sh; do
    plain_file "$prefix/$file" && [ -x "$prefix/$file" ] || return 1
  done
  # Compare the launcher with the write_launcher heredoc in this verified manager.
  awk '
    /<<\047LAUNCHER\047$/ { copy=1; next }
    copy && /^LAUNCHER$/ { closed=1; exit }
    copy
    END { exit !closed }
  ' "$scratch/installed-manager" > "$scratch/expected-launcher" || return 1
  cmp -s "$scratch/expected-launcher" "$prefix/bin/decfit" &&
    cmp -s "$scratch/installed-manager" "$prefix/install.sh" &&
    cmp -s "$installed/uninstall-cli.sh" "$prefix/uninstall-cli.sh"
)
show_run() {
  quoted=$(printf '%s\n' "$prefix/bin/decfit" | sed "s/'/'\\\\''/g")
  printf "Run: '%s'\n" "$quoted"
}
already_installed() {
  printf 'DecFit %s is already installed.\n' "$version"
  show_run
  exit 0
}
same_release=false
if [ -e "$prefix" ] || [ -L "$prefix" ]; then
  [ -d "$prefix" ] && [ ! -L "$prefix" ] && plain_file "$prefix/.decfit-cli-owned" &&
    [ "$(cat "$prefix/.decfit-cli-owned")" = 'DecFit CLI store v2' ] ||
    fail 'The prefix exists outside a DecFit CLI store. Choose a different prefix.'
  if verify_installed; then
    [ -n "$archive" ] || already_installed
    same_release=true
  else
    [ "$replace" = true ] || fail 'Use --replace to replace or repair this DecFit CLI store.'
  fi
fi

need tar
bundle=decfit-$version-$platform
package=$scratch/$bundle.tar.gz
if [ -n "$archive" ]; then
  [ -f "$archive" ] && cp -- "$archive" "$package" || fail 'Cannot read the archive passed to --archive.'
else
  case "$url" in
    https://*)
      need curl
      printf 'Downloading DecFit %s for %s.\n' "$version" "$platform"
      curl --disable --fail --location --proto '=https' --proto-redir '=https' --silent --show-error \
        --output "$package" -- "$url" || fail 'The DecFit archive download failed.'
      ;;
    gh://github.com/repos/*)
      endpoint=${url#gh://github.com/}
      printf '%s\n' "$endpoint" | awk '/^repos\/[a-zA-Z0-9-]+\/[a-zA-Z0-9_.-]+\/releases\/assets\/[0-9]+$/ { ok=1 } END { exit !ok }' ||
        fail 'The installer has an invalid GitHub asset URL.'
      command -v gh >/dev/null 2>&1 || fail 'Use GitHub CLI with access to this release, or use --archive with the downloaded file.'
      printf 'Downloading DecFit %s for %s.\n' "$version" "$platform"
      GH_PROMPT_DISABLED=1 GH_DEBUG= gh api --hostname github.com -H 'Accept: application/octet-stream' "$endpoint" > "$package" ||
        fail 'Cannot download the GitHub release asset. Check your draft access or use --archive.'
      ;;
    '') fail 'This installer has no download URL for this platform. Use --archive with the fixed release file.' ;;
    *) fail 'The installer has an unsupported download URL.' ;;
  esac
fi
[ "$(sha256 < "$package")" = "$archive_hash" ] || fail 'The archive does not match the release SHA-256.'
tar -xzf "$package" -C "$scratch" || fail 'Cannot extract the verified DecFit archive.'
manifest=$scratch/$bundle/SHA256SUMS
plain_file "$manifest" && [ "$(sha256 < "$manifest")" = "$manifest_hash" ] ||
  fail 'The package manifest does not match the release SHA-256.'
if [ "$same_release" = true ]; then already_installed; fi
set -- --prefix "$prefix"
if [ "$replace" = true ]; then set -- "$@" --replace; fi
/bin/sh "$scratch/$bundle/install.sh" "$@"
show_run
