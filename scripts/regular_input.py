"""Finite regular-file inputs for maintainer release and archive checks."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import tempfile

MAX_MANIFEST_BYTES = 1024 * 1024
MAX_IDENTITY_BYTES = 16 * 1024 * 1024
MAX_ARCHIVE_MEMBERS = 100000
MAX_EXPANDED_BYTES = 512 * 1024 * 1024


def _check(metadata, size, maximum):
    if (not stat.S_ISREG(metadata.st_mode) or
            getattr(metadata, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)):
        raise ValueError("Release/archive input must be a plain regular file")
    if size is not None and (not isinstance(size, int) or isinstance(size, bool) or size < 0 or metadata.st_size != size):
        raise ValueError("Archive size differs from expected identity")
    if maximum is not None and metadata.st_size > maximum:
        raise ValueError("Release/archive input exceeds its size limit")


@contextmanager
def open_regular(path, *, size=None, maximum=None):
    path = Path(path)
    _check(path.lstat(), size, maximum)
    flags = os.O_RDONLY
    for option in ("O_NOFOLLOW", "O_NONBLOCK", "O_CLOEXEC", "O_BINARY"):
        flags |= getattr(os, option, 0)
    descriptor = os.open(path, flags)
    with os.fdopen(descriptor, "rb") as handle:
        _check(os.fstat(handle.fileno()), size, maximum)
        yield handle


def read_regular(path, maximum):
    with open_regular(path, maximum=maximum) as handle:
        data = handle.read(maximum + 1)
        if len(data) > maximum:
            raise ValueError("Release/archive input grew beyond its size limit")
        return data


def read_json(path, maximum=MAX_MANIFEST_BYTES):
    return json.loads(read_regular(path, maximum).decode("utf-8-sig"))


def copy_pinned(source, output, size, digest):
    if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("Archive SHA-256 identity is invalid")
    _check(os.fstat(source.fileno()), size, None)
    hashed, copied = hashlib.sha256(), 0
    while True:
        block = source.read(min(1024 * 1024, size - copied + 1))
        if not block:
            break
        copied += len(block)
        if copied > size:
            raise ValueError("Archive grew beyond its admitted size")
        hashed.update(block)
        output.write(block)
    if copied != size or hashed.hexdigest() != digest:
        raise ValueError("Archive size or SHA-256 identity differs")


def hash_regular(path):
    with open_regular(path) as handle:
        size = os.fstat(handle.fileno()).st_size
        hashed, copied = hashlib.sha256(), 0
        while True:
            block = handle.read(min(1024 * 1024, size - copied + 1))
            if not block:
                break
            copied += len(block)
            if copied > size:
                raise ValueError("Hash input grew beyond its admitted size")
            hashed.update(block)
        if copied != size:
            raise ValueError("Hash input changed size")
        return hashed.hexdigest()


@contextmanager
def verified_archive(path, size, digest):
    # Parsers use the same checked private bytes, never reopen a mutable input.
    with open_regular(path, size=size) as source, tempfile.TemporaryFile(mode="w+b") as private:
        copy_pinned(source, private, size, digest)
        private.seek(0)
        yield private


class ArchiveBudget:
    """Aggregate outer and nested payload budget; not a process RSS guarantee."""
    def __init__(self, members=MAX_ARCHIVE_MEMBERS, expanded=MAX_EXPANDED_BYTES):
        self.maximum_members, self.maximum_expanded = members, expanded
        self.members = self.expanded = 0

    def reserve(self, size):
        if not isinstance(size, int) or isinstance(size, bool) or size < 0:
            raise ValueError("Archive member size is invalid")
        if self.members + 1 > self.maximum_members or self.expanded + size > self.maximum_expanded:
            raise ValueError("Archive member/expanded budget exceeded")
        self.members += 1
        self.expanded += size

    @staticmethod
    def read(handle, size):
        data = handle.read(size + 1)
        if len(data) != size:
            raise ValueError("Archive member size differs")
        return data
