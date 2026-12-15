#!/usr/bin/env python3
"""Package a prebuilt Linux x86_64 CLI. Users do not build software."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
from release_common import (finish_posix, sha, source_identity, version,
                            verified_onnx_profile, copy_onnx_profile)

ROOT = Path(__file__).resolve().parent.parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--onnx-runtime-package", type=Path, required=True,
                        help="Fixed Microsoft.ML.OnnxRuntime NuGet CPU package")
    args = parser.parse_args()
    with verified_onnx_profile(args.onnx_runtime_package, "linux") as profile:
        package(args, parser, profile)


def package(args, parser, profile):
    elf = subprocess.check_output(["readelf", "-h", str(args.bin)], text=True)
    if "Advanced Micro Devices X86-64" not in elf:
        parser.error("expected Linux x86_64 ELF CLI")
    bundle = args.output / ("decfit-" + version() + "-linux-x86_64")
    if bundle.exists():
        parser.error("output bundle exists; use a new output directory")
    (bundle / "bin").mkdir(parents=True)
    shutil.copy2(args.bin, bundle / "bin/decfit")
    copy_onnx_profile(bundle / "bin", profile)
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        shutil.copy2(ROOT / name, bundle / name)
    shutil.copytree(ROOT / "licenses", bundle / "licenses")
    (bundle / "manifests").mkdir()
    shutil.copy2(ROOT / "assets/linux/llama-cpu-manifest.json", bundle / "manifests/llama.json")
    for name in ("install.sh", "uninstall-cli.sh"):
        shutil.copy2(ROOT / "packaging" / name, bundle / name)
    (bundle / "README.txt").write_text(
        "DecFit " + version() + " for Linux x86_64.\n"
        "Run ./bin/decfit to select a model. Balanced uses matching integrated bindings, then RAM gate and model download size.\n"
        "Evidence: Ubuntu 24.04.3, Intel N100, 15.37 GiB. Other hosts are unverified.\n"
        "The CLI needs glibc 2.39, AVX2 and FMA. Runtime ABI limits do not extend CLI support.\n"
        "The ONNX runtime is included. Models and other fixed runtimes are downloaded on demand. No development tools are required.\n"
        "Kev/Von use private prebuilt Python and fixed CPU wheels. Docker is not used.\n"
        "Optional install: ./install.sh --prefix /absolute/dedicated/decfit\n"
        "Update from a new full package with --replace. Use --rollback to restore the previous CLI.\n"
        "Services bind to 127.0.0.1. Stop services before ./uninstall-cli.sh.\n"
        "CLI removal retains model caches. Model removal uses decfit --model MODEL uninstall.\n"
        "Check the archive SHA-256 against the release notes before use.\n")
    identity = source_identity(args.bin, "linux", "x86_64")
    if sha(bundle / "bin/decfit") != identity["binary_sha256"]:
        raise ValueError("Packaged CLI differs from the verified build")
    versions = subprocess.check_output(["readelf", "--version-info", str(args.bin)], text=True)
    glibc = sorted(set(re.findall(r"GLIBC_([0-9.]+)", versions)), key=lambda item: tuple(map(int, item.split("."))))
    if not glibc:
        parser.error("CLI glibc identity is missing")
    identity.update(cli_minimum_glibc=glibc[-1], elf_version_info=versions,
                    elf_dynamic=subprocess.check_output(["readelf", "-d", str(args.bin)], text=True))
    print(json.dumps(finish_posix(bundle, identity, args.output), indent=2))


if __name__ == "__main__":
    main()
