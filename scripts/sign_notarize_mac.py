#!/usr/bin/env python3
"""Maintainer: prepare a signed package, then finalize that exact accepted stage."""
import argparse
from contextlib import contextmanager
import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import sys
from regular_input import read_json, hash_regular, MAX_IDENTITY_BYTES, ArchiveBudget, MAX_ARCHIVE_MEMBERS, MAX_EXPANDED_BYTES
import prepare_first_release as release_validation


PATH = re.compile(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*")
REQUIRED = {"bin/decfit", "LICENSE", "THIRD_PARTY_NOTICES.md", "build-identity.json", "install.sh", "uninstall-cli.sh"}
DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
FILE_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK


def run(argv):
    return subprocess.check_output(list(map(str, argv)), text=True, stderr=subprocess.STDOUT)


def mac_acl(fd, clear=False):
    """Darwin extended ACLs can grant rights that mode bits do not describe."""
    if sys.platform != "darwin":
        return
    libc = ctypes.CDLL(None, use_errno=True)
    libc.acl_free.argtypes = [ctypes.c_void_p]
    if clear:
        libc.acl_init.argtypes = [ctypes.c_int]
        libc.acl_init.restype = ctypes.c_void_p
        libc.acl_set_fd_np.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
        acl = libc.acl_init(0)
        if not acl:
            raise OSError(ctypes.get_errno(), "Cannot initialize private output ACL")
        try:
            if libc.acl_set_fd_np(fd, acl, 0x100):
                raise OSError(ctypes.get_errno(), "Cannot set private output ACL")
        finally:
            libc.acl_free(acl)
    libc.acl_get_fd_np.argtypes = [ctypes.c_int, ctypes.c_int]
    libc.acl_get_fd_np.restype = ctypes.c_void_p
    libc.acl_get_entry.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_void_p)]
    libc.acl_get_tag_type.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_int)]
    libc.acl_get_permset_mask_np.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint64)]
    acl = libc.acl_get_fd_np(fd, 0x100)
    if not acl:
        if ctypes.get_errno() == errno.ENOENT:
            return
        raise OSError(ctypes.get_errno(), "Cannot verify output ancestor ACL")
    try:
        index = 0
        while True:
            entry = ctypes.c_void_p()
            if libc.acl_get_entry(acl, index, ctypes.byref(entry)):
                if ctypes.get_errno() in (errno.EINVAL, errno.ENOENT):
                    break
                raise OSError(ctypes.get_errno(), "Cannot inspect output ancestor ACL")
            index = -1
            tag, mask = ctypes.c_int(), ctypes.c_uint64()
            if libc.acl_get_tag_type(entry, ctypes.byref(tag)) or libc.acl_get_permset_mask_np(entry, ctypes.byref(mask)):
                raise OSError(ctypes.get_errno(), "Cannot inspect output ancestor rights")
            write = sum(1 << bit for bit in (2, 4, 5, 6, 8, 10, 12, 13))
            if tag.value == 1 and mask.value & write:
                raise ValueError("Output ancestor ACL permits modification; use a private directory")
    finally:
        libc.acl_free(acl)


def trusted_parent(fd):
    info = os.fstat(fd)
    if info.st_uid not in (0, os.geteuid()) or (info.st_mode & 0o022 and not (info.st_uid == 0 and info.st_mode & stat.S_ISVTX)):
        raise ValueError("Output ancestor permits unsafe replacement; use a private directory")
    mac_acl(fd)
    if sys.platform.startswith("linux"):
        try:
            os.getxattr(fd, "system.posix_acl_access")
        except OSError as error:
            if error.errno not in (errno.ENODATA, errno.ENOTSUP, errno.EOPNOTSUPP):
                raise
        else:
            raise ValueError("Output ancestor has an extended ACL; use a private directory without an ACL")


@contextmanager
def directory(path, trusted=False):
    """Open every component without resolving or following a link."""
    path = Path(os.path.abspath(path))
    fd = os.open("/", DIRECTORY_FLAGS)
    try:
        if trusted:
            trusted_parent(fd)
        for part in path.parts[1:]:
            new = os.open(part, DIRECTORY_FLAGS, dir_fd=fd)
            os.close(fd)
            fd = new
            if trusted:
                trusted_parent(fd)
        yield fd
    finally:
        os.close(fd)


def regular(fd):
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ValueError("Package requires independent regular files; links and special files are forbidden")
    return info


def fingerprint(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_mode, info.st_nlink)


@contextmanager
def input_file(root, name):
    parts = name.split("/")
    parent = os.dup(root)
    try:
        for part in parts[:-1]:
            new = os.open(part, DIRECTORY_FLAGS, dir_fd=parent)
            os.close(parent)
            parent = new
        fd = os.open(parts[-1], FILE_FLAGS, dir_fd=parent)
        try:
            regular(fd)
            yield fd
        finally:
            os.close(fd)
    finally:
        os.close(parent)


def inventory(root):
    files, directories = set(), set()
    count = 1  # The package root is also an outer directory member.
    def walk(fd, prefix=""):
        nonlocal count
        for leaf in os.listdir(fd):
            count += 1
            if count > MAX_ARCHIVE_MEMBERS:
                raise ValueError("Package member budget exceeded")
            name = prefix + leaf
            if not PATH.fullmatch(name) or any(p in (".", "..") for p in name.split("/")):
                raise ValueError("Unsupported package path")
            info = os.stat(leaf, dir_fd=fd, follow_symlinks=False)
            if stat.S_ISDIR(info.st_mode):
                child = os.open(leaf, DIRECTORY_FLAGS, dir_fd=fd)
                try:
                    actual = os.fstat(child)
                    if (actual.st_dev, actual.st_ino) != (info.st_dev, info.st_ino):
                        raise ValueError("Package directory changed during admission")
                    directories.add(name)
                    walk(child, name + "/")
                finally:
                    os.close(child)
            elif stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
                files.add(name)
            else:
                raise ValueError("Package contains a link, hardlink, or special file")
    walk(root)
    return files, directories


def read_manifest(root):
    with input_file(root, "SHA256SUMS") as fd:
        before = regular(fd)
        if before.st_size > 16 * 1024 * 1024:
            raise ValueError("Package checksum list is too large")
        with os.fdopen(os.dup(fd), "rb") as handle:
            contents = handle.read(16 * 1024 * 1024 + 1)
        if len(contents) > 16 * 1024 * 1024:
            raise ValueError("Package checksum list grew beyond the limit")
        if fingerprint(before) != fingerprint(regular(fd)):
            raise ValueError("Package checksum list changed during admission")
    expected = {}
    for line in contents.decode("ascii").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
        if not match or not PATH.fullmatch(match[2]) or any(p in (".", "..") for p in match[2].split("/")) or match[2] == "SHA256SUMS" or match[2] in expected:
            raise ValueError("Invalid or duplicate package checksum entry")
        expected[match[2]] = match[1]
        if len(expected) >= MAX_ARCHIVE_MEMBERS:
            raise ValueError("Package member budget exceeded")
    if not REQUIRED <= expected.keys():
        raise ValueError("A complete package and build identity are required")
    return expected, contents


def approved_inventory(root, expected):
    directories = {parent.as_posix() for name in expected for parent in Path(name).parents if parent != Path(".")}
    if inventory(root) != (set(expected) | {"SHA256SUMS"}, directories):
        raise ValueError("Complete package file/directory set differs from the approved checksum list")


def digest_file(root, name, destination=None):
    with input_file(root, name) as fd:
        before = regular(fd)
        result = hashlib.sha256()
        count = 0
        with os.fdopen(os.dup(fd), "rb") as handle:
            for block in iter(lambda: handle.read(1024 * 1024), b""):
                result.update(block)
                count += len(block)
                if count > before.st_size:
                    raise ValueError("Package file grew beyond its admitted size")
                if destination is not None:
                    destination.write(block)
        if count != before.st_size or fingerprint(before) != fingerprint(regular(fd)):
            raise ValueError("Package file changed while copying or hashing")
        return result.hexdigest(), before.st_mode


def verify_stage(root, expected, changed=()):
    approved_inventory(root, expected)
    actual = {}
    for name, digest in expected.items():
        actual[name] = digest_file(root, name)[0]
        if name not in changed and actual[name] != digest:
            raise ValueError("An unapproved package payload changed: " + name)
    return actual


def write_new(root, name, contents):
    temporary = ".signing-" + secrets.token_hex(16)
    fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=root)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(contents)
            # Approved package metadata must remain readable in the delivered DMG.
            # Its containing output directory stays private during preparation.
            os.fchmod(handle.fileno(), 0o644)
        os.replace(temporary, name, src_dir_fd=root, dst_dir_fd=root)
    finally:
        try:
            os.unlink(temporary, dir_fd=root)
        except FileNotFoundError:
            pass


def require_identity(identity):
    if not identity.startswith("Developer ID Application:"):
        raise ValueError("Public signing requires Developer ID Application")


CONTRACT_SCHEMA = 2
RUNTIME_MANIFEST = "share/decfit/runtimes/llama.cpp/manifest.json"


def fixed_runtime(expected):
    if RUNTIME_MANIFEST not in expected:
        raise ValueError("The fixed native runtime manifest is required")
    return RUNTIME_MANIFEST


def trusted_runtime():
    # The verifier checkout, never candidate metadata, supplies authoritative pins.
    return read_json(release_validation.ROOT / "assets/macos/llama-aarch64-manifest.json")


@contextmanager
def package_snapshot(package, output):
    """Admit once and copy only the fixed file set into a new private output."""
    output = Path(os.path.abspath(output))
    # Existing output ancestors must be trusted; create only the requested new leaf.
    with directory(package) as source, directory(output.parent, trusted=True) as parent:
        expected, manifest = read_manifest(source)
        preflight_directory(source, expected)
        runtime_manifest = fixed_runtime(expected)
        os.mkdir(output.name, 0o700, dir_fd=parent)
        with directory(output, trusted=True) as private:
            mac_acl(private, clear=True)
            os.fchmod(private, 0o700)
            os.mkdir("decfit", 0o755, dir_fd=private)
            os.chmod("decfit", 0o755, dir_fd=private)
        stage = output / "decfit"
        with directory(stage) as staged:
            for name in sorted(expected):
                target = stage / name
                target.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
                fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
                with os.fdopen(fd, "wb") as destination:
                    digest, mode = digest_file(source, name, destination)
                    if digest != expected[name]:
                        raise ValueError("Package payload differs from approved checksum: " + name)
                    os.fchmod(destination.fileno(), 0o755 if mode & 0o111 else 0o644)
            for approved_dir in sorted({parent for name in expected for parent in Path(name).parents if parent != Path(".")}):
                os.chmod(stage / approved_dir, 0o755, follow_symlinks=False)
            write_new(staged, "SHA256SUMS", manifest)
            # Catch added inputs or replaced links without ever copying them.
            approved_inventory(source, expected)
            if read_manifest(source) != (expected, manifest):
                raise ValueError("Package checksum list changed during copy")
            build, _ = verify_mac_snapshot(staged, expected, manifest)
            yield stage, staged, expected, manifest, runtime_manifest, build


def verify_snapshot(root, expected, manifest):
    verify_stage(root, expected)
    if digest_file(root, "SHA256SUMS")[0] != hashlib.sha256(manifest).hexdigest():
        raise ValueError("Package checksum list changed after admission")


def preflight_directory(root, expected):
    """Reserve every outer member and byte before buffering any payload."""
    approved_inventory(root, expected)
    budget = ArchiveBudget(MAX_ARCHIVE_MEMBERS, MAX_EXPANDED_BYTES)
    directories = {parent for name in expected for parent in Path(name).parents if parent != Path(".")}
    for _ in range(len(directories) + 1):
        budget.reserve(0)
    metadata = {}
    for name in sorted(set(expected) | {"SHA256SUMS"}):
        with input_file(root, name) as fd:
            metadata[name] = regular(fd)
            if metadata[name].st_mode & 0o6000:
                raise ValueError("Formal POSIX package must not contain setuid or setgid members")
            budget.reserve(metadata[name].st_size)
    return budget, metadata


def verify_mac_snapshot(root, expected, manifest):
    budget, metadata = preflight_directory(root, expected)
    files, modes = {}, {}
    for name, admitted in metadata.items():
        with input_file(root, name) as fd:
            if fingerprint(regular(fd)) != fingerprint(admitted):
                raise ValueError("Package changed after semantic admission")
            with os.fdopen(os.dup(fd), "rb") as handle:
                files[name] = budget.read(handle, admitted.st_size)
            if fingerprint(regular(fd)) != fingerprint(admitted):
                raise ValueError("Package changed during semantic admission")
            modes[name] = admitted.st_mode
    if files["SHA256SUMS"] != manifest:
        raise ValueError("Package checksum list changed after admission")
    return release_validation.verify_mac_directory(files, modes, budget=budget)


def sign_package(package, output, identity):
    require_identity(identity)
    output = Path(os.path.abspath(output))
    with package_snapshot(package, output) as (stage, staged, expected, manifest, runtime_manifest, build):
        entitlements = output / "entitlements.plist"
        entitlements.write_text('''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.cs.disable-library-validation</key><true/></dict></plist>
''', encoding="utf-8")
        run(["codesign", "--force", "--options", "runtime", "--timestamp", "--entitlements", entitlements, "--sign", identity, stage / "bin/decfit"])
        signed = verify_stage(staged, expected, {"bin/decfit"})
        if digest_file(staged, "SHA256SUMS")[0] != hashlib.sha256(manifest).hexdigest():
            raise ValueError("Signer changed the approved checksum list")
        run(["codesign", "--verify", "--strict", "--verbose=2", stage / "bin/decfit"])
        verify_snapshot(staged, signed, manifest)
        build.update(binary_sha256=signed["bin/decfit"], release_status="signed local candidate; downloaded entry not yet accepted")
        write_new(staged, "build-identity.json", (json.dumps(build, indent=2) + "\n").encode())
        signed["build-identity.json"] = digest_file(staged, "build-identity.json")[0]
        # The original approved names are fixed. Never discover new approved inputs here.
        signed_manifest = "".join(f"{signed[name]}  {name}\n" for name in sorted(expected)).encode("ascii")
        write_new(staged, "SHA256SUMS", signed_manifest)
        verify_snapshot(staged, signed, signed_manifest)
        record = dict(schema_version=CONTRACT_SCHEMA, contract="fixed-native-runtime-v2",
                      **package_identity(signed, signed_manifest, runtime_manifest), identity=identity,
                      notarized=False, public_release_ready=False, input_checksums_sha256=hashlib.sha256(manifest).hexdigest(),
                      )
        (output / "signing.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        print("Signed stage prepared. Use --prepared to create the notarized DMG from this stage.")
        return record


def saved_record(prepared):
    with directory(prepared) as root, input_file(root, "signing.json") as fd:
        before = regular(fd)
        if before.st_size > MAX_IDENTITY_BYTES:
            raise ValueError("Signing record is too large")
        with os.fdopen(os.dup(fd), "rb") as handle:
            contents = handle.read(MAX_IDENTITY_BYTES + 1)
        if len(contents) > MAX_IDENTITY_BYTES or fingerprint(before) != fingerprint(regular(fd)):
            raise ValueError("Signing record changed during admission")
    record = json.loads(contents)
    if not isinstance(record, dict) or record.get("schema_version") != CONTRACT_SCHEMA or record.get("contract") != "fixed-native-runtime-v2":
        raise ValueError("Signing record requires fixed native runtime contract v2; historical wheel records cannot be reused")
    return record


def package_identity(expected, manifest, runtime_manifest):
    return dict(binary_sha256=expected["bin/decfit"], runtime_manifest_sha256=expected[runtime_manifest],
                runtime_archive_sha256=trusted_runtime()["archive_sha256"],
                prepared_checksums_sha256=hashlib.sha256(manifest).hexdigest())


def require_prepared_identity(record, actual):
    if any(record.get(name) != digest for name, digest in actual.items()):
        raise ValueError("Prepared package differs from its saved signing record")


def finalize_package(prepared, output, identity, notary_profile):
    """Verify the saved signed CLI and create its separate notarized DMG."""
    require_identity(identity)
    if not notary_profile:
        raise ValueError("Finalization requires --notary-profile")
    prepared = Path(os.path.abspath(prepared))
    output = Path(os.path.abspath(output))
    record = saved_record(prepared)
    if record.get("identity") != identity or record.get("notarized") is not False or record.get("public_release_ready") is not False:
        raise ValueError("A matching prepared signing record is required")
    with package_snapshot(prepared / "decfit", output) as (stage, staged, expected, manifest, runtime_manifest, _):
        actual_identity = package_identity(expected, manifest, runtime_manifest)
        require_prepared_identity(record, actual_identity)
        verify_snapshot(staged, expected, manifest)
        run(["codesign", "--verify", "--strict", "--verbose=2", stage / "bin/decfit"])
        verify_snapshot(staged, expected, manifest)
        dmg = output / "decfit-macos-arm64.dmg"
        run(["hdiutil", "create", "-volname", "DecFit", "-srcfolder", stage, "-format", "UDZO", dmg])
        verify_snapshot(staged, expected, manifest)
    run(["codesign", "--timestamp", "--sign", identity, dmg])
    run(["codesign", "--verify", "--strict", "--verbose=2", dmg])
    result = json.loads(run(["xcrun", "notarytool", "submit", dmg, "--keychain-profile", notary_profile, "--wait", "--output-format", "json"]))
    record["notary_result"] = result
    (output / "signing.json").write_text(json.dumps(record, indent=2) + "\n")
    if result.get("status") != "Accepted":
        raise ValueError("Notarization was not Accepted; inspect signing.json")
    run(["xcrun", "stapler", "staple", dmg])
    run(["xcrun", "stapler", "validate", dmg])
    record.update(notarized=True, dmg_sha256=hash_regular(dmg))
    (output / "signing.json").write_text(json.dumps(record, indent=2) + "\n")
    print(json.dumps(record, indent=2))
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--package", type=Path, help="Prepare: unpacked complete package to copy and sign once")
    mode.add_argument("--prepared", type=Path, help="Finalize: saved preparation directory with decfit/ and signing.json; never re-sign its CLI")
    parser.add_argument("--output", type=Path, required=True, help="New directory beneath an existing private parent")
    parser.add_argument("--identity", required=True, help="Developer ID Application identity in the keychain")
    parser.add_argument("--notary-profile", help="Finalize only: existing keychain profile; do not pass passwords")
    args = parser.parse_args()
    try:
        if args.prepared:
            finalize_package(args.prepared, args.output, args.identity, args.notary_profile)
        else:
            if args.notary_profile:
                parser.error("Use --notary-profile with --prepared")
            sign_package(args.package, args.output, args.identity)
    except (ValueError, OSError) as error:
        parser.exit(2, str(error) + "\n")


if __name__ == "__main__":
    main()
