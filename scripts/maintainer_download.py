#!/usr/bin/env python3
"""Download selected fixed Hub files into a checked, caller-owned POSIX root.

Existing valid files are reused. Existing invalid files are preserved and cause
an error. Plain partials can resume; they are copied into a private new file,
never opened for writing. Windows downloads fail closed until equivalent
descriptor-based leaf operations are available.
"""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat
import urllib.parse
import urllib.request

from audit_output import output_parent, write_report
from regular_input import MAX_IDENTITY_BYTES

BLOCK = 1024 * 1024
REPORT = "verified-files.json"
DIRECTORY_FLAGS = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
FILE_FLAGS = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NONBLOCK", 0)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("Duplicate metadata field")
        result[key] = value
    return result


def parts(name):
    if not isinstance(name, str) or not name or len(name) > 4096:
        raise ValueError("Invalid relative Hub path")
    result = name.split("/")
    for component in result:
        if (not re.fullmatch(r"[A-Za-z0-9_.-]{1,255}", component)
                or component in (".", "..") or component.endswith(".")
                or component.lower().startswith(".decfit-")
                or re.fullmatch(r"(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?", component, re.IGNORECASE)):
            raise ValueError("Unsafe relative Hub path")
    return result


def metadata(raw, selected, reserved=()):
    document = json.loads(raw, object_pairs_hook=unique_object)
    if not isinstance(document, dict):
        raise ValueError("Hub metadata must be an object")
    repo = document.get("id")
    repo_parts = parts(repo)
    if len(repo_parts) not in (1, 2) or any(not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,95}", p) for p in repo_parts):
        raise ValueError("Invalid Hub repository ID")
    revision = document.get("sha")
    if not isinstance(revision, str) or not re.fullmatch(r"[0-9a-f]{40}", revision) or revision == "0" * 40:
        raise ValueError("Invalid fixed Hub revision")
    siblings = document.get("siblings")
    if not isinstance(siblings, list) or not siblings:
        raise ValueError("Hub metadata has no file inventory")
    files = {}
    for item in siblings:
        if not isinstance(item, dict):
            raise ValueError("Invalid Hub file metadata")
        name = item.get("rfilename")
        parts(name)
        key = name.lower()
        if key in files or key.split("/")[0] in {REPORT, *reserved} or any(p.lower().endswith(".part") for p in name.split("/")):
            raise ValueError("Hub file names collide with each other or local download state")
        size = item.get("size")
        if type(size) is not int or not 0 <= size <= (1 << 63) - 1:
            raise ValueError("Invalid fixed Hub file size")
        if "lfs" in item:
            lfs = item["lfs"]
            if (not isinstance(lfs, dict) or not isinstance(lfs.get("sha256"), str)
                    or not re.fullmatch(r"[0-9a-f]{64}", lfs["sha256"])
                    or ("size" in lfs and (type(lfs["size"]) is not int or lfs["size"] != size))):
                raise ValueError("Invalid fixed Hub LFS identity")
        elif not isinstance(item.get("blobId"), str) or not re.fullmatch(r"[0-9a-f]{40}", item["blobId"]):
            raise ValueError("Invalid fixed Hub Git blob identity")
        files[key] = item
    for key in files:
        if any("/".join(key.split("/")[:n]) in files for n in range(1, len(key.split("/")))):
            raise ValueError("Hub file is also used as a parent directory")
    if (not isinstance(selected, (list, tuple)) or not selected
            or not all(isinstance(name, str) for name in selected) or len(selected) != len(set(selected))):
        raise ValueError("Select distinct fixed Hub files")
    admitted = []
    for name in selected:
        parts(name)
        item = files.get(name.lower())
        if item is None or item["rfilename"] != name:
            raise ValueError("Selected file is absent from fixed Hub metadata")
        admitted.append(item)
    return repo, revision, admitted


def checked(info, directory=False):
    if (not (stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode))
            or getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
            or info.st_uid != os.geteuid() or info.st_mode & 0o022
            or (not directory and info.st_nlink != 1)):
        raise ValueError("Download paths must be caller-owned plain entries without links, unsafe write access, or special files")
    return info


def fingerprint(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_mode, info.st_nlink, info.st_uid)


def checked_descriptor(descriptor, directory=False):
    info = checked(os.fstat(descriptor), directory)
    # Reuse the existing maintainer ACL policy as well as mode/owner checks.
    # Import only on the supported POSIX path; Windows fails before any write.
    from sign_notarize_mac import trusted_parent
    trusted_parent(descriptor)
    return info


@contextmanager
def parent(root, components):
    descriptor = os.dup(root)
    try:
        checked_descriptor(descriptor, directory=True)
        for component in components:
            try:
                os.mkdir(component, 0o700, dir_fd=descriptor)
            except FileExistsError:
                pass
            child = os.open(component, DIRECTORY_FLAGS, dir_fd=descriptor)
            os.close(descriptor)
            descriptor = child
            checked_descriptor(descriptor, directory=True)
        yield descriptor
    finally:
        os.close(descriptor)


@contextmanager
def existing(directory, name):
    try:
        descriptor = os.open(name, FILE_FLAGS, dir_fd=directory)
    except FileNotFoundError:
        yield None
        return
    try:
        checked_descriptor(descriptor)
        yield descriptor
    finally:
        os.close(descriptor)


def hashes(descriptor, size):
    before = checked_descriptor(descriptor)
    if before.st_size != size:
        return None
    os.lseek(descriptor, 0, os.SEEK_SET)
    sha256 = hashlib.sha256()
    blob = hashlib.sha1(f"blob {size}\0".encode())
    count = 0
    while block := os.read(descriptor, BLOCK):
        count += len(block)
        if count > size:
            raise ValueError("Fixed Hub file changed during validation")
        sha256.update(block)
        blob.update(block)
    if count != size or fingerprint(checked_descriptor(descriptor)) != fingerprint(before):
        raise ValueError("Fixed Hub file changed during validation")
    return sha256.hexdigest(), blob.hexdigest()


def valid(result, item):
    return result is not None and (result[0] == item["lfs"]["sha256"] if "lfs" in item else result[1] == item["blobId"])


def write_all(descriptor, block):
    view = memoryview(block)
    while view:
        count = os.write(descriptor, view)
        if count <= 0:
            raise OSError("Cannot write private download stage")
        view = view[count:]


def activate(directory, temporary, name):
    # link creates the destination atomically and refuses an existing name.
    # Unlike rename, it cannot overwrite a file planted after an absence check.
    os.link(temporary, name, src_dir_fd=directory, dst_dir_fd=directory, follow_symlinks=False)
    os.unlink(temporary, dir_fd=directory)


def download(directory, name, item, url):
    partial = name + ".part"
    with existing(directory, name) as dest, existing(directory, partial) as old_partial:
        offset = os.fstat(old_partial).st_size if old_partial is not None else 0
        if offset > item["size"]:
            raise ValueError("Existing partial exceeds the fixed file size; it was preserved")
        if old_partial is not None and offset == item["size"] and not valid(hashes(old_partial, offset), item):
            raise ValueError("Existing complete partial differs from fixed metadata; it was preserved")
        if dest is not None:
            result = hashes(dest, item["size"])
            if not valid(result, item):
                raise ValueError("Existing destination differs from fixed metadata; preserve it and choose an empty location or remove that selected file explicitly")
            current = checked(os.stat(name, dir_fd=directory, follow_symlinks=False))
            if fingerprint(current) != fingerprint(os.fstat(dest)):
                raise ValueError("Existing destination changed during validation")
            return result[0]
        temporary = ".decfit-hf-" + secrets.token_hex(16)
        descriptor = os.open(temporary, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | getattr(os, "O_CLOEXEC", 0), 0o600, dir_fd=directory)
        partial_before = None
        try:
            if old_partial is not None:
                before = partial_before = fingerprint(checked_descriptor(old_partial))
                os.lseek(old_partial, 0, os.SEEK_SET)
                copied = 0
                while block := os.read(old_partial, BLOCK):
                    copied += len(block)
                    if copied > offset:
                        raise ValueError("Existing partial changed during its private copy")
                    write_all(descriptor, block)
                if copied != offset or fingerprint(checked_descriptor(old_partial)) != before:
                    raise ValueError("Existing partial changed during its private copy")
            if offset != item["size"]:
                headers = {"Range": f"bytes={offset}-"} if offset else {}
                with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=120) as response:
                    if response.status == 206:
                        content_range = re.fullmatch(r"bytes ([0-9]+)-([0-9]+)/([0-9]+)", response.headers.get("Content-Range", ""))
                        if (not content_range or int(content_range[1]) != offset
                                or int(content_range[2]) != item["size"] - 1 or int(content_range[3]) != item["size"]):
                            raise ValueError("Download Content-Range differs from the fixed file")
                    elif response.status == 200:
                        if response.headers.get("Content-Range") is not None:
                            raise ValueError("Unexpected Content-Range on a full download")
                        # The server can decline Range. Restart only our private file.
                        os.ftruncate(descriptor, 0)
                        os.lseek(descriptor, 0, os.SEEK_SET)
                    else:
                        raise ValueError("Unexpected fixed Hub download response")
                    length = response.headers.get("Content-Length")
                    remaining = item["size"] - (offset if response.status == 206 else 0)
                    if length is not None and (not re.fullmatch(r"[0-9]+", length) or int(length) != remaining):
                        raise ValueError("Download Content-Length differs from the fixed remaining size")
                    while block := response.read(BLOCK):
                        if os.lseek(descriptor, 0, os.SEEK_CUR) + len(block) > item["size"]:
                            raise ValueError("Download exceeds the fixed file size")
                        write_all(descriptor, block)
            os.fsync(descriptor)
            result = hashes(descriptor, item["size"])
            if not valid(result, item):
                raise ValueError("Downloaded file failed fixed size or hash validation; existing files were preserved")
            activate(directory, temporary, name)
            if old_partial is not None:
                # Unlinking this entry cannot follow it into another directory.
                current = os.stat(partial, dir_fd=directory, follow_symlinks=False)
                if fingerprint(current) == partial_before:
                    os.unlink(partial, dir_fd=directory)
            return result[0]
        except BaseException:
            # Preserve progress for a new download without replacing any old
            # partial. A later attempt can resume its own checked plain file.
            size = os.fstat(descriptor).st_size
            if old_partial is None and 0 < size < item["size"]:
                try:
                    checked_descriptor(descriptor)
                    os.fsync(descriptor)
                    activate(directory, temporary, partial)
                except FileExistsError:
                    pass
            raise
        finally:
            os.close(descriptor)
            try:
                os.unlink(temporary, dir_fd=directory)
            except FileNotFoundError:
                pass


def check_report(directory, repo, revision):
    with existing(directory, REPORT) as descriptor:
        if descriptor is None:
            return
        before = checked_descriptor(descriptor)
        if before.st_size > MAX_IDENTITY_BYTES:
            raise ValueError("Existing download report is too large; it was preserved")
        raw = bytearray()
        while block := os.read(descriptor, min(BLOCK, MAX_IDENTITY_BYTES + 1 - len(raw))):
            raw.extend(block)
            if len(raw) > MAX_IDENTITY_BYTES:
                raise ValueError("Existing download report grew; it was preserved")
        document = json.loads(raw, object_pairs_hook=unique_object)
        if (not isinstance(document, dict) or document.get("repo") != repo
                or document.get("revision") != revision or not isinstance(document.get("files"), list)
                or fingerprint(checked_descriptor(descriptor)) != fingerprint(before)):
            raise ValueError("Existing download report has another identity; it was preserved")


def fetch_fixed(meta, root, selected, *, snapshot_layout=True, report=True, on_verified=None):
    repo, revision, items = metadata(meta, selected, reserved=() if snapshot_layout else ("metadata.json",))
    if os.name != "posix" or not hasattr(os, "O_NOFOLLOW"):
        raise ValueError("This maintainer download requires POSIX no-follow directory descriptors; Windows execution is not supported")
    root = Path(os.path.abspath(root))
    records = []
    with output_parent(root / ".decfit-hf-anchor") as root_fd:
        checked_descriptor(root_fd, directory=True)
        with parent(root_fd, [*repo.split("/"), revision] if snapshot_layout else []) as snapshot:
            # Check the state report before any download or overwrite.
            if report:
                check_report(snapshot, repo, revision)
            for item in items:
                name = item["rfilename"]
                components = name.split("/")
                url = f"https://huggingface.co/{repo}/resolve/{revision}/{urllib.parse.quote(name, safe='/')}?download=true"
                with parent(snapshot, components[:-1]) as directory:
                    digest = download(directory, components[-1], item, url)
                records.append(dict(name=name, size=item["size"], sha256=digest, url=url))
                if report:
                    check_report(snapshot, repo, revision)
                    write_report(Path(REPORT), snapshot, dict(repo=repo, revision=revision, files=records))
                if on_verified is not None:
                    on_verified(repo, records[-1])
    return records


