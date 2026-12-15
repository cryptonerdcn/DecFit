#!/usr/bin/env python3
"""Fetch fixed large audit assets with curl, then check size and SHA-256."""

if not __debug__:
    raise RuntimeError('This maintainer tool requires Python without optimization; required checks use assert.')

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import time
import urllib.parse


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1048576), b""):
            h.update(block)
    return h.hexdigest()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--root", type=Path, required=True)
    p.add_argument("--repo", required=True)
    p.add_argument("--revision", required=True)
    p.add_argument("--name", action="append", required=True)
    a = p.parse_args()
    directory = a.root / a.repo / a.revision
    metadata = json.loads((directory / "metadata.json").read_text())
    assert metadata["sha"] == a.revision
    report = {"repo": a.repo, "revision": a.revision, "assets": [], "completed": False}
    output = directory / "large-download.json"
    for name in a.name:
        assert not Path(name).is_absolute() and all(x not in ("", ".", "..") for x in name.split("/"))
        asset = next(row for row in metadata["siblings"] if row["rfilename"] == name)
        expected = asset["lfs"]["sha256"]
        path = directory / name
        part = Path(str(path) + ".part")
        assert not path.is_symlink() and not part.is_symlink()
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists() and path.stat().st_size == asset["size"] and sha(path) == expected:
            report["assets"].append({"name": name, "size": asset["size"], "sha256": expected, "already_valid": True})
            continue
        url = f"https://huggingface.co/{a.repo}/resolve/{a.revision}/{urllib.parse.quote(name, safe='/')}?download=true"
        log = directory / (path.name + ".curl.txt")
        started = time.perf_counter()
        print("Fetch", name, asset["size"], flush=True)
        for attempt in range(1, 4):
            with log.open("a") as handle:
                result = subprocess.run(["/usr/bin/curl", "--location", "--fail", "--show-error", "--connect-timeout", "15", "--max-time", "1800",
                                         "--continue-at", "-", "--output", str(part), url], stdout=handle, stderr=subprocess.STDOUT, timeout=1810)
            if result.returncode == 33 and part.exists():
                # curl refuses to append when the server ignores Range. Retry fresh.
                part.unlink()
            if result.returncode == 0:
                if part.stat().st_size == asset["size"] and sha(part) == expected:
                    part.replace(path)
                    break
                part.unlink()
            if attempt == 3:
                raise RuntimeError(f"{name}: fixed download failed; see {log}")
            time.sleep(attempt)
        report["assets"].append({"name": name, "size": asset["size"], "sha256": expected,
                                  "elapsed_s": time.perf_counter()-started, "attempts": attempt})
        output.write_text(json.dumps(report, indent=2) + "\n")
    report["completed"] = True
    output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
