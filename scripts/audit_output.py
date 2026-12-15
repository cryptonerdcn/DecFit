"""Current-run audit report publication through checked atomic output paths."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import stat


def plain_directory(metadata):
    if (not stat.S_ISDIR(metadata.st_mode) or
            getattr(metadata, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)):
        raise ValueError("Audit output parent must be a plain directory, without links or reparse points")


@contextmanager
def output_parent(path):
    """Anchor writes to checked directories; never follow an output link.

    POSIX writes use the final directory descriptor. Windows holds each parent
    open without delete sharing, so a parent cannot be renamed or exchanged
    for a reparse point while path-based atomic replacement takes place.
    """
    parent = path.parent
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                                      wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
        kernel.CreateFileW.restype = wintypes.HANDLE
        kernel.GetFileInformationByHandleEx.argtypes = [wintypes.HANDLE, ctypes.c_int,
                                                        wintypes.LPVOID, wintypes.DWORD]
        kernel.GetFileInformationByHandleEx.restype = wintypes.BOOL
        kernel.CloseHandle.argtypes = [wintypes.HANDLE]
        kernel.CloseHandle.restype = wintypes.BOOL
        class AttributeTag(ctypes.Structure):
            _fields_ = [("attributes", wintypes.DWORD), ("tag", wintypes.DWORD)]
        handles = []
        try:
            for directory in reversed([parent, *parent.parents]):
                if directory != Path(path.anchor):
                    try:
                        directory.mkdir(mode=0o700)
                    except FileExistsError:
                        pass
                handle = kernel.CreateFileW(str(directory), 0x80, 0x3, None, 3,
                                            0x02000000 | 0x00200000, None)
                if handle == ctypes.c_void_p(-1).value:
                    raise ctypes.WinError(ctypes.get_last_error())
                handles.append(handle)
                metadata = AttributeTag()
                if not kernel.GetFileInformationByHandleEx(handle, 9, ctypes.byref(metadata), ctypes.sizeof(metadata)):
                    raise ctypes.WinError(ctypes.get_last_error())
                if not metadata.attributes & 0x10 or metadata.attributes & 0x400:
                    raise ValueError("Audit output parent must be a plain directory, without links or reparse points")
            yield None
        finally:
            for handle in reversed(handles):
                kernel.CloseHandle(handle)
        return
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | getattr(os, "O_CLOEXEC", 0)
    descriptor = os.open(path.anchor, flags)
    try:
        plain_directory(os.fstat(descriptor))
        for part in parent.parts[1:]:
            try:
                os.mkdir(part, 0o700, dir_fd=descriptor)
            except FileExistsError:
                pass
            child = os.open(part, flags, dir_fd=descriptor)
            try:
                plain_directory(os.fstat(child))
            except BaseException:
                os.close(child)
                raise
            os.close(descriptor)
            descriptor = child
        yield descriptor
    finally:
        os.close(descriptor)


def write_report(path, directory, value):
    """Atomically replace one regular output entry with a private new file."""
    name = path.name if directory is not None else path
    relative = {"dir_fd": directory} if directory is not None else {}
    try:
        metadata = os.stat(name, follow_symlinks=False, **relative)
    except FileNotFoundError:
        pass
    else:
        if (not stat.S_ISREG(metadata.st_mode) or
                getattr(metadata, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)):
            raise ValueError("Audit output must be a plain regular file, without links or reparse points")
    temporary = ".decfit-audit-" + secrets.token_hex(16)
    temporary_path = temporary if directory is not None else path.parent / temporary
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    descriptor = os.open(temporary_path, flags, 0o600, **relative)
    try:
        with os.fdopen(descriptor, "wb") as handle:
            handle.write((json.dumps(value, indent=2) + "\n").encode())
            handle.flush()
            os.fsync(handle.fileno())
        if directory is None:
            os.replace(temporary_path, path)
        else:
            os.replace(temporary_path, path.name, src_dir_fd=directory, dst_dir_fd=directory)
    finally:
        try:
            os.unlink(temporary_path, **relative)
        except FileNotFoundError:
            pass


