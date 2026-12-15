#!/bin/sh
# Manage a dedicated user CLI store. Keep model caches and old CLI generations.
set -eu
umask 077
LC_ALL=C
export LC_ALL
prefix="${HOME}/.local/decfit"
action=install
replace=false
while [ "$#" -gt 0 ]; do
  case "$1" in
    --prefix) [ "$#" -ge 2 ] || exit 2; prefix=$2; shift 2 ;;
    --replace) replace=true; shift ;;
    --rollback|--status|--uninstall)
      [ "$action" = install ] || { echo 'Choose one action.' >&2; exit 2; }
      action=${1#--}; shift ;;
    *) echo 'Usage: ./install.sh [--prefix /absolute/decfit/path] [--replace|--rollback|--status|--uninstall]' >&2; exit 2 ;;
  esac
done
case "$prefix" in /*) ;; *) echo 'Use an absolute dedicated prefix.' >&2; exit 2 ;; esac
case "$prefix" in /|"$HOME"|*/../*|*/..|*/./*|*/.|*/) echo 'Unsafe prefix.' >&2; exit 2 ;; esac
case "$prefix" in *[[:cntrl:]]*) echo 'Prefix contains control characters.' >&2; exit 2 ;; esac
source_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
# The store can contain executable manager files. Every existing ancestor must
# prevent another user from replacing them. No existing parent is chmodded.
host_os=$(/usr/bin/uname -s)
owner_uid=$(/usr/bin/id -u)
case "$host_os" in Darwin|Linux) ;; *) echo 'Cannot verify directory permissions on this OS.' >&2; exit 3 ;; esac
check_entry() (
  checked=$1
  [ ! -L "$checked" ] && { [ -d "$checked" ] || [ -f "$checked" ]; } || { echo 'Package/store path must use plain files or directories.' >&2; exit 3; }
  if [ "$host_os" = Darwin ]; then
    metadata=$(/usr/bin/stat -f '%u %p' "$checked") || exit 3
  else
    metadata=$(/usr/bin/stat -c '%u %a' -- "$checked") || exit 3
  fi
  uid=${metadata%% *}; permissions=${metadata#* }
  case "$uid:$permissions" in *[!0-9:]*|:*) echo 'Cannot read directory ownership or mode.' >&2; exit 3 ;; esac
  case "$permissions" in *[!0-7]*) exit 3 ;; esac
  [ "$uid" = "$owner_uid" ] || [ "$uid" = 0 ] || { echo 'Store ancestor belongs to another user.' >&2; exit 3; }
  bits=$((0$permissions))
  if [ "$((bits & 022))" -ne 0 ]; then
    [ -d "$checked" ] && [ "$uid" = 0 ] && [ "$((bits & 01000))" -ne 0 ] || { echo 'Store ancestor permits shared writes. Use a private parent.' >&2; exit 3; }
  fi
  if [ "$host_os" = Darwin ]; then
    # Deny entries cannot grant replacement. Read-only grants are allowed;
    # every unknown or modifying grant fails closed, including inherited ACLs.
    acl=$(/bin/ls -lde "$checked") || exit 3
    printf '%s\n' "$acl" | /usr/bin/awk '
      NR==1 { next }
      /^[[:space:]]*[0-9]+: / {
        # The decision is the last word before the permission list. A
        # principal name containing "deny" must not hide an allow entry.
        decision=$0; sub(/ [^ ]+$/, "", decision); sub(/^.* /, "", decision);
        if (decision=="deny") next;
        if (decision!="allow") exit 1;
        sub(/^.* allow /, ""); n=split($0, rights, ",");
        for (i=1;i<=n;i++) if (rights[i] !~ /^(read|list|search|execute|readattr|readextattr|readsecurity|file_inherit|directory_inherit|limit_inherit|only_inherit|inherited)$/) exit 1;
        next;
      }
      { exit 1 }
    ' || { echo 'Store ancestor ACL permits modification or cannot be verified.' >&2; exit 3; }
  else
    # Do not require users to install an ACL utility. Refuse extended ACLs
    # when the base system tools cannot establish all of their rights.
    listing=$(/bin/ls -ldn -- "$checked") || exit 3
    mode=${listing%% *}
    case "$mode" in *+) echo 'Store ancestor has an extended ACL. Use a private parent without an ACL.' >&2; exit 3 ;; esac
  fi
)
check_directory() {
  [ -d "$1" ] && [ ! -L "$1" ] || { echo 'Store path must use plain directories.' >&2; return 1; }
  check_entry "$1"
}
check_ancestors() (
  checked=$1
  while :; do
    [ ! -L "$checked" ] || { echo 'Prefix must not follow symbolic links.' >&2; exit 3; }
    if [ -e "$checked" ]; then check_directory "$checked" || exit 3; fi
    [ "$checked" != / ] || break
    checked=$(dirname -- "$checked")
  done
)
private_mkdir() (
  created=$1
  if [ -e "$created" ] || [ -L "$created" ]; then check_directory "$created"; exit; fi
  parent=$(dirname -- "$created")
  private_mkdir "$parent" || exit 3
  check_directory "$parent" || exit 3
  mkdir -m 700 -- "$created" || exit 3
  # Only this newly created directory can have its inherited ACL removed.
  if [ "$host_os" = Darwin ]; then /bin/chmod -N "$created" || exit 3; fi
  /bin/chmod 700 "$created" || exit 3
  check_directory "$created"
)
check_ancestors "$prefix" || exit 3
if [ "$host_os" = Linux ] && [ -x /usr/bin/sha256sum ]; then hash_tool=/usr/bin/sha256sum; hash_args='';
elif [ -x /usr/bin/shasum ]; then hash_tool=/usr/bin/shasum; hash_args='-a 256';
else echo 'System SHA-256 tool is missing.' >&2; exit 3; fi
hash() { "$hash_tool" $hash_args "$1" | awk '{print $1}'; }
valid_id() { [ "${#1}" -eq 64 ] && case "$1" in *[!0-9a-f]*) false ;; *) true ;; esac; }
temps=''
locked=false
manager_tmp='';remove_tmp='';launcher_tmp='';state_tmp=''
cleanup() {
  for item in $temps; do rm -rf -- "$item"; done
  for kind in manager remove launcher state; do
    case "$kind" in manager) item=$manager_tmp ;; remove) item=$remove_tmp ;; launcher) item=$launcher_tmp ;; state) item=$state_tmp ;; esac
    [ -z "$item" ] || rm -f -- "$item"
  done
  [ "$locked" = false ] || rmdir -- "$prefix/.install-lock"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM
inventory_tree() {
  tree=$1
  sums=${2:-"$tree/SHA256SUMS"}
  [ -d "$tree" ] && [ ! -L "$tree" ] && [ -f "$tree/SHA256SUMS" ] && [ ! -L "$tree/SHA256SUMS" ] || return 1
  [ -f "$sums" ] && [ ! -L "$sums" ] || return 1
  kinds=$(mktemp /tmp/decfit-files.XXXXXXXX)
  expected=$(mktemp /tmp/decfit-files.XXXXXXXX)
  actual=$(mktemp /tmp/decfit-files.XXXXXXXX)
  raw_files=$(mktemp /tmp/decfit-files.XXXXXXXX)
  temps="$temps $kinds $expected $actual $raw_files"
  # Do not hide traversal errors in a pipeline or ignore non-file entries.
  find "$tree" ! -type d ! -type f -print > "$kinds" || return 1
  [ ! -s "$kinds" ] || { echo 'Package has links or special entries.' >&2; return 1; }
  awk '
    { h=substr($0,1,64); p=substr($0,67);
      if (length(h)!=64 || h ~ /[^0-9a-f]/ || substr($0,65,2)!="  " ||
          p !~ /^[a-zA-Z0-9_.-]+(\/[a-zA-Z0-9_.-]+)*$/ ||
          p ~ /(^|\/)\.\.?($|\/)/ || p=="SHA256SUMS" || seen[p]++) exit 1;
      print p; n++;
    }
    END { if (n==0) exit 1; }
  ' "$sums" > "$expected" || return 1
  sort -o "$expected" "$expected" || return 1
  (cd "$tree" && find . -type f ! -path ./SHA256SUMS -print) > "$raw_files" || return 1
  sed 's|^./||' "$raw_files" > "$actual" || return 1
  sort -o "$actual" "$actual" || return 1
  cmp -s "$expected" "$actual" || { echo 'Package file list differs.' >&2; return 1; }
  for required in bin/decfit LICENSE THIRD_PARTY_NOTICES.md build-identity.json install.sh uninstall-cli.sh; do
    [ -f "$tree/$required" ] && [ ! -L "$tree/$required" ] || { echo 'Complete package is required.' >&2; return 1; }
  done
}
verify_tree() {
  inventory_tree "$1" "${2:-$1/SHA256SUMS}" || return 1
  (cd "$tree" && "$hash_tool" $hash_args -c "$sums" >/dev/null) || return 1
}
snapshot_package() {
  snapshot_source=$1
  snapshot_tree=$2
  # These permission checks do not change the source. They exclude other-user
  # replacement while base-system copying takes a private byte snapshot.
  check_ancestors "$snapshot_source" || return 1
  check_entry "$snapshot_source/SHA256SUMS" || return 1
  snapshot_control=$(mktemp -d /tmp/decfit-admission.XXXXXXXX)
  temps="$temps $snapshot_control"
  snapshot_manifest="$snapshot_control/SHA256SUMS"
  cp -R -P "$snapshot_source/SHA256SUMS" "$snapshot_manifest" || return 1
  [ -f "$snapshot_manifest" ] && [ ! -L "$snapshot_manifest" ] || return 1
  snapshot_hash=$(hash "$snapshot_manifest")
  valid_id "$snapshot_hash" || return 1
  inventory_tree "$snapshot_source" "$snapshot_manifest" || return 1
  find "$snapshot_source" -print > "$snapshot_control/entries" || return 1
  while IFS= read -r snapshot_entry; do
    check_entry "$snapshot_entry" || return 1
  done < "$snapshot_control/entries"
  awk '{print substr($0,67)}' "$snapshot_manifest" > "$snapshot_control/files" || return 1
  while IFS= read -r snapshot_name; do
    private_mkdir "$snapshot_tree/$(dirname -- "$snapshot_name")" || return 1
    # Recursive no-follow mode copies a special node as a node instead of
    # reading a FIFO. Every resulting entry is checked before it can run.
    cp -R -P "$snapshot_source/$snapshot_name" "$snapshot_tree/$snapshot_name" || return 1
    [ -f "$snapshot_tree/$snapshot_name" ] && [ ! -L "$snapshot_tree/$snapshot_name" ] || return 1
  done < "$snapshot_control/files"
  cp -R -P "$snapshot_manifest" "$snapshot_tree/SHA256SUMS" || return 1
  verify_tree "$snapshot_tree" "$snapshot_manifest" || return 1
  [ "$(hash "$snapshot_tree/SHA256SUMS")" = "$snapshot_hash" ] || return 1
}
owned() {
  [ -f "$prefix/.decfit-cli-owned" ] && [ ! -L "$prefix/.decfit-cli-owned" ] &&
    [ "$(cat "$prefix/.decfit-cli-owned")" = 'DecFit CLI store v2' ]
}
read_state() {
  [ -f "$prefix/.decfit-cli-state" ] && [ ! -L "$prefix/.decfit-cli-state" ] || return 1
  active=$(sed -n '1p' "$prefix/.decfit-cli-state")
  active_hash=$(sed -n '2p' "$prefix/.decfit-cli-state")
  previous=$(sed -n '3p' "$prefix/.decfit-cli-state")
  previous_hash=$(sed -n '4p' "$prefix/.decfit-cli-state")
  [ "$(wc -l < "$prefix/.decfit-cli-state" | tr -d ' ')" = 4 ] || return 1
  valid_id "$active" && valid_id "$active_hash" || return 1
  if [ "$previous" = none ]; then [ "$previous_hash" = none ]; else valid_id "$previous" && valid_id "$previous_hash"; fi
}
verify_generation() {
  [ -d "$prefix/generations" ] && [ ! -L "$prefix/generations" ] || return 1
  generation="$prefix/generations/$1"
  verify_tree "$generation" && [ "$(hash "$generation/SHA256SUMS")" = "$2" ]
}
write_state() {
  state_tmp=$(mktemp "$prefix/.state.XXXXXXXX")
  printf '%s\n%s\n%s\n%s\n' "$1" "$2" "$3" "$4" > "$state_tmp"
  mv -- "$state_tmp" "$prefix/.decfit-cli-state"
}
write_launcher() {
  cat > "$1" <<'LAUNCHER'
#!/bin/sh
set -eu
launch_dir=${0%/*}
[ "$launch_dir" != "$0" ] || launch_dir=.
store=$(CDPATH= cd -- "$launch_dir/.." && pwd -P)
IFS= read -r id < "$store/.decfit-cli-state"
[ "${#id}" -eq 64 ] || exit 3
case "$id" in *[!0-9a-f]*) exit 3 ;; esac
[ ! -L "$store/generations" ] && [ ! -L "$store/generations/$id" ] || exit 3
exec "$store/generations/$id/bin/decfit" "$@"
LAUNCHER
}
if [ "$action" = install ]; then
  case "$prefix" in "$source_dir"|"$source_dir"/*) echo 'Install outside the source package.' >&2; exit 3 ;; esac
  stage=$(mktemp -d /tmp/decfit-generation.XXXXXXXX)
  temps="$temps $stage"
  snapshot_package "$source_dir" "$stage" || { echo 'Package snapshot verification failed.' >&2; exit 3; }
  new_package_hash=$snapshot_hash
  "$stage/bin/decfit" --version >/dev/null || { echo 'CLI cannot run on this system.' >&2; exit 3; }
  verify_tree "$stage" && [ "$(hash "$stage/SHA256SUMS")" = "$new_package_hash" ] || { echo 'Admitted package changed during compatibility check.' >&2; exit 3; }
  if [ -e "$prefix" ]; then
    [ "$replace" = true ] || { echo 'Choose a new prefix, or use --replace for an owned store.' >&2; exit 3; }
    owned || { echo 'Existing path is not an owned DecFit CLI store.' >&2; exit 3; }
  else
    private_mkdir "$prefix"
    printf '%s\n' 'DecFit CLI store v2' > "$prefix/.decfit-cli-owned"
    /bin/chmod 600 "$prefix/.decfit-cli-owned"
  fi
else
  owned || { echo 'This is not a DecFit CLI store.' >&2; exit 3; }
fi
for managed in "$prefix/bin" "$prefix/generations"; do
  if [ -e "$managed" ] || [ -L "$managed" ]; then check_directory "$managed" || exit 3; fi
done
mkdir -- "$prefix/.install-lock" 2>/dev/null || { echo 'Another CLI operation holds the store lock.' >&2; exit 3; }
locked=true
active=none;active_hash=none;previous=none;previous_hash=none
if [ -e "$prefix/.decfit-cli-state" ]; then
  read_state || { echo 'Stored CLI state is invalid.' >&2; exit 3; }
fi
case "$action" in
  status)
    [ "$active" != none ] && verify_generation "$active" "$active_hash" || exit 3
    printf 'Active: %s\nPrevious: %s\n' "$active" "$previous" ;;
  rollback)
    [ "$previous" != none ] && verify_generation "$previous" "$previous_hash" || { echo 'No valid previous CLI is available.' >&2; exit 3; }
    write_state "$previous" "$previous_hash" "$active" "$active_hash"
    printf 'Restored previous CLI. Run: %s/bin/decfit\n' "$prefix" ;;
  uninstall)
    [ ! -L "$prefix/generations" ] && [ ! -L "$prefix/bin" ] || exit 3
    for item in "$prefix"/* "$prefix"/.[!.]* "$prefix"/..?*; do
      [ -e "$item" ] || [ -L "$item" ] || continue
      case "${item##*/}" in generations|bin|install.sh|uninstall-cli.sh|.decfit-cli-owned|.decfit-cli-state|.install-lock) ;;
        *) echo 'Store has unknown files. Keep them before CLI removal.' >&2; exit 3 ;;
      esac
    done
    locked=false
    rm -rf -- "$prefix"
    printf 'Removed CLI store. Model caches were retained.\n' ;;
  install)
    [ ! -L "$prefix/generations" ] && [ ! -L "$prefix/bin" ] || exit 3
    private_mkdir "$prefix/generations"
    private_mkdir "$prefix/bin"
    verify_tree "$stage" && [ "$(hash "$stage/SHA256SUMS")" = "$new_package_hash" ] || { echo 'Admitted package verification failed.' >&2; exit 3; }
    new_hash=$new_package_hash
    # Hash the private stage identity directly; never create a predictable
    # sidecar beside the reserved directory in a shared temporary parent.
    new_id=$(printf '%s\n%s\n' "$new_hash" "$stage" | "$hash_tool" $hash_args | awk '{print $1}')
    mv -- "$stage" "$prefix/generations/$new_id"
    verify_generation "$new_id" "$new_hash" || { echo 'Installed generation verification failed.' >&2; exit 3; }
    manager_tmp=$(mktemp "$prefix/.installer.XXXXXXXX")
    remove_tmp=$(mktemp "$prefix/.remover.XXXXXXXX")
    launcher_tmp=$(mktemp "$prefix/bin/.launcher.XXXXXXXX")
    admitted_tree="$prefix/generations/$new_id"
    cp -R -P "$admitted_tree/install.sh" "$manager_tmp"
    cp -R -P "$admitted_tree/uninstall-cli.sh" "$remove_tmp"
    [ -f "$manager_tmp" ] && [ ! -L "$manager_tmp" ] && [ -f "$remove_tmp" ] && [ ! -L "$remove_tmp" ] || exit 3
    cmp -s "$manager_tmp" "$admitted_tree/install.sh" && cmp -s "$remove_tmp" "$admitted_tree/uninstall-cli.sh" || exit 3
    verify_generation "$new_id" "$new_hash" || { echo 'Admitted manager inputs changed.' >&2; exit 3; }
    mv -- "$manager_tmp" "$prefix/install.sh";manager_tmp=''
    mv -- "$remove_tmp" "$prefix/uninstall-cli.sh";remove_tmp=''
    write_launcher "$launcher_tmp"
    chmod +x "$launcher_tmp" "$prefix/install.sh" "$prefix/uninstall-cli.sh"
    mv -- "$launcher_tmp" "$prefix/bin/decfit";launcher_tmp=''
    write_state "$new_id" "$new_hash" "$active" "$active_hash"
    printf 'Installed: %s/bin/decfit\nOld CLI generations and model caches were retained.\n' "$prefix" ;;
esac
