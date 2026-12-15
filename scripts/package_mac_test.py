#!/usr/bin/env python3
"""Bundle a prebuilt Mac CLI and trusted fixed native download metadata."""
import argparse
import json
from pathlib import Path
import shutil
from release_common import (finish_posix, sha, source_identity, version,
                            verified_onnx_profile, copy_onnx_profile)
from regular_input import read_json

ROOT = Path(__file__).resolve().parent.parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/release/decfit")
    parser.add_argument("--output", type=Path, default=ROOT / "target/mac-test")
    parser.add_argument("--onnx-runtime-package", type=Path, required=True,
                        help="Fixed Microsoft.ML.OnnxRuntime NuGet CPU package")
    args = parser.parse_args()
    with verified_onnx_profile(args.onnx_runtime_package, "macos") as profile:
        package(args, parser, profile)


def package(args, parser, profile):
    source_manifest = ROOT / "assets/macos/llama-aarch64-manifest.json"
    manifest = read_json(source_manifest)
    bundle = args.output / ("decfit-" + version() + "-macos-arm64")
    if bundle.exists():
        parser.error("output bundle exists; use a new output directory")
    (bundle / "bin").mkdir(parents=True)
    shutil.copy2(args.bin, bundle / "bin/decfit")
    copy_onnx_profile(bundle / "bin", profile)
    runtime = bundle / "share/decfit/runtimes/llama.cpp"
    runtime.mkdir(parents=True)
    shutil.copy2(source_manifest, runtime / "manifest.json")
    for name in ("THIRD_PARTY_NOTICES.md", "LICENSE"):
        shutil.copy2(ROOT / name, bundle / name)
    shutil.copytree(ROOT / "licenses", bundle / "licenses")
    (bundle / "README.txt").write_text(
        "DecFit " + version() + " for macOS on Apple Silicon.\n"
        "Keep bin/ and share/ together. Run ./bin/decfit to select a model.\n"
        "Actual evidence: macOS 27, M4 Pro, 48 GiB. Other Macs are unverified.\n"
        "macOS 14 is a runtime build target, not an accepted system version.\n"
        "The ONNX runtime is included. Models and other fixed runtimes are downloaded on demand. No development tools are required.\n"
        "Esc cancels deployment, Enter retries, q retains a ready service.\n"
        "Optional install: ./install.sh --prefix /absolute/dedicated/decfit\n"
        "Update from a new full package with --replace. Use --rollback to restore a retained CLI.\n"
        "Stop services before CLI removal.\n"
        "This build has no Developer ID signature or Apple notarization.\n")
    for name in ("install.sh", "uninstall-cli.sh"):
        shutil.copy2(ROOT / "packaging" / name, bundle / name)
    # Keep the original build path: its adjacent dep-info (or bound sidecar)
    # describes the compiler inputs before the CLI is copied into a package.
    identity = source_identity(args.bin, "macos", "aarch64")
    if sha(bundle / "bin/decfit") != identity["binary_sha256"]:
        raise ValueError("Packaged CLI differs from the verified build")
    result = finish_posix(bundle, identity, args.output, {"runtime_manifest_sha256": sha(source_manifest), "runtime_archive_sha256": manifest["archive_sha256"]})
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
