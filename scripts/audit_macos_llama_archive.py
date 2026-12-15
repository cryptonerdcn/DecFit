"""Derive a managed macOS llama.cpp inventory from its fixed trusted archive."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import posixpath
import tarfile
from regular_input import read_json, verified_archive

ROOT = Path(__file__).resolve().parent.parent


def fixed_archive(architecture):
    if architecture not in {"aarch64", "x86_64"}:
        raise ValueError("No fixed macOS runtime for this architecture")
    fixed = read_json(ROOT / "assets/macos" / ("llama-" + architecture + "-manifest.json"))
    if fixed.get("platform") != "macos" or fixed.get("architecture") != architecture:
        raise ValueError("Fixed macOS manifest target differs")
    return {key: fixed[key] for key in ("version", "source_commit", "archive", "archive_size", "archive_sha256", "library_files")
            if key in fixed}


def safe_name(name):
    path = PurePosixPath(name)
    if path.is_absolute() or not path.parts or ".." in path.parts or "\\" in name:
        raise ValueError("Unsafe runtime archive path")
    return path.as_posix()


def derive(archive, architecture):
    fixed = fixed_archive(architecture)
    files, links, directories, seen = {}, {}, set(), set()
    with verified_archive(archive, fixed["archive_size"], fixed["archive_sha256"]) as handle, tarfile.open(fileobj=handle, mode="r:*") as distribution:
        for member in distribution:
            name = safe_name(member.name)
            if name in seen:
                raise ValueError("Duplicate archive path")
            seen.add(name)
            for parent in PurePosixPath(name).parents:
                if parent.as_posix() != ".":
                    directories.add(parent.as_posix())
            if member.isdir():
                directories.add(name)
            elif member.isfile():
                digest = hashlib.sha256()
                with distribution.extractfile(member) as handle:
                    for data in iter(lambda: handle.read(1024 * 1024), b""):
                        digest.update(data)
                files[name] = dict(size=member.size, sha256=digest.hexdigest())
            elif member.issym():
                links[name] = safe_name(member.linkname)
            else:
                raise ValueError("Unsupported runtime archive member")
    for name, target in links.items():
        target = posixpath.normpath(str(PurePosixPath(name).parent / target))
        visited = {name}
        while target in links:
            if target in visited:
                raise ValueError("Runtime archive link cycle")
            visited.add(target)
            target = posixpath.normpath(str(PurePosixPath(target).parent / links[target]))
        if target not in files:
            raise ValueError("Runtime archive link does not resolve to an internal file")
    if not set(fixed.get("library_files", [])).issubset(files):
        raise ValueError("Fixed library profile is not present in the archive")
    return dict(schema_version=1, platform="macos", architecture=architecture,
                **fixed, files=files, links=links, directories=sorted(directories))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--architecture", required=True, choices=("aarch64", "x86_64"))
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    document = derive(args.archive, args.architecture)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(document, sort_keys=True, indent=2) + "\n")


if __name__ == "__main__":
    main()
