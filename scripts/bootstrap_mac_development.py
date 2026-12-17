#!/usr/bin/env python3
"""Build fixed maintainer environments. This is not a product installer."""

if not __debug__:
    raise RuntimeError('This maintainer tool requires Python without optimization; required checks use assert.')

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
PROFILES = ("onnx", "kev", "decider", "sdk", "bge")


def digest(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--profile", action="append", choices=PROFILES)
    p.add_argument("--offline", action="store_true")
    p.add_argument("--uv", default="uv")
    a = p.parse_args()
    if subprocess.check_output([a.uv, "--version"], text=True).split()[1] != "0.13.6":
        p.error("current maintainer environments require fixed uv 0.13.6; select it with --uv")
    cache = ROOT / ".development-cache"
    identity = json.loads((ROOT / "assets/development/interpreter.json").read_text())
    python = cache / f"python/cpython-{identity['version']}-macos-aarch64-none/bin/python3.12"
    if not python.exists() and not a.offline:
        archive = cache / "python" / f"cpython-{identity['version']}-{identity['build']}.tar.gz"
        archive.parent.mkdir(parents=True, exist_ok=True)
        if not archive.exists() or archive.stat().st_size != identity["archive_size"] or digest(archive) != identity["archive_sha256"]:
            with tempfile.NamedTemporaryFile(dir=archive.parent, prefix=".python-download-", delete=False) as f:
                part = Path(f.name)
                try:
                    with urllib.request.urlopen(identity["source"], timeout=120) as response:
                        size = 0
                        for block in iter(lambda: response.read(1048576), b""):
                            size += len(block)
                            if size > identity["archive_size"]:
                                p.error("CPython archive exceeds its fixed size")
                            f.write(block)
                    f.flush()
                    os.fsync(f.fileno())
                    if size != identity["archive_size"] or digest(part) != identity["archive_sha256"]:
                        p.error("CPython archive checksum differs")
                    part.replace(archive)
                finally:
                    part.unlink(missing_ok=True)
        with tempfile.TemporaryDirectory(dir=archive.parent, prefix="restore-") as stage:
            with tarfile.open(archive) as tar:
                for item in tar.getmembers():
                    path = Path(stage) / item.name
                    if not path.resolve().is_relative_to(Path(stage).resolve()):
                        p.error("CPython archive path is invalid")
                    if item.issym() and not (path.parent / item.linkname).resolve().is_relative_to(Path(stage).resolve()):
                        p.error("CPython archive link is invalid")
                tar.extractall(stage)
            (Path(stage) / "python").rename(python.parent.parent)
    if not python.exists() or digest(python) != identity["executable_sha256"]:
        p.error("restore the fixed full CPython installation described in docs/maintainers/mac-development.md")
    env = dict(os.environ, UV_CACHE_DIR=str(cache / "uv"),
               UV_PYTHON_DOWNLOADS="never", PYTHONDONTWRITEBYTECODE="1")
    if a.offline:
        env["UV_OFFLINE"] = "1"
    report = {"python": identity, "profiles": {}, "offline": a.offline}
    for profile in a.profile or PROFILES:
        # Keep previous numerical reference environments. New defaults must not
        # reuse an old interpreter only because its venv directory exists.
        dest = cache / "envs" / identity["version"] / profile
        dest.parent.mkdir(parents=True, exist_ok=True)
        log = cache / f"bootstrap-{profile}.txt"
        commands = [] if (dest / "pyvenv.cfg").exists() else [
            [a.uv, "venv", "--python", str(python), str(dest)]]
        commands.append([a.uv, "pip", "sync", "--python", str(dest / "bin/python"),
                         "--require-hashes", "--no-build",
                         str(ROOT / f"assets/development/{profile}.lock")])
        # Native GGUF references use the separately fixed b12020 Rust probe.
        # This profile keeps tokenizer/Torch tooling and installs no retired
        # llama-cpp-python wheel into a new maintainer environment.
        with log.open("w") as f:
            for cmd in commands:
                f.write(json.dumps(cmd) + "\n"); f.flush()
                subprocess.run(cmd, cwd=ROOT, env=env, stdout=f, stderr=subprocess.STDOUT, check=True)
        code = ("import importlib.metadata as m,json,sys; "
                "print(json.dumps({'prefix':sys.prefix,'base_prefix':sys.base_prefix,"
                "'packages':{d.metadata['Name']:d.version for d in m.distributions()}}))")
        info = json.loads(subprocess.check_output([str(dest / "bin/python"), "-c", code], env=env))
        assert Path(info["base_prefix"]).is_relative_to(cache / "python"), info
        info["lock_sha256"] = digest(ROOT / f"assets/development/{profile}.lock")
        info["log"] = str(log)
        report["profiles"][profile] = info
        print(f"Ready: {profile} ({len(info['packages'])} fixed packages)", flush=True)
    (cache / "environments.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
