#!/usr/bin/env python3
"""Authenticate the publisher and verify a complete candidate archive.

The public key fingerprint and expected source must come from an independent
trusted channel. A key supplied only by the candidate is not a trust root.
This is not the end-user runtime and does not install OpenSSL or Python.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from prepare_first_release import formal_metadata_json, verify_package_manifest
from regular_input import MAX_MANIFEST_BYTES, read_regular


def verify_signature(manifest, signature, public_key, expected_key_sha256, expected_source, openssl="openssl"):
    if not re.fullmatch(r"[0-9a-f]{64}", expected_key_sha256):
        raise ValueError("An independent SHA-256 public key fingerprint is required")
    if not re.fullmatch(r"[0-9a-f]{40}", expected_source):
        raise ValueError("An exact expected source commit is required")
    key = read_regular(public_key, 64 * 1024)
    manifest_bytes = read_regular(manifest, MAX_MANIFEST_BYTES)
    signature_bytes = read_regular(signature, 64 * 1024)
    if openssl == "openssl":
        if os.name == "nt":
            raise ValueError("Windows maintainer verification requires an explicit trusted absolute OpenSSL path")
        openssl = shutil.which("openssl", path=os.defpath)
        if not openssl:
            raise ValueError("A trusted maintainer OpenSSL executable is unavailable")
    executable = Path(openssl)
    if not executable.is_absolute() or not executable.is_file():
        raise ValueError("OpenSSL must be an explicit trusted absolute executable")
    executable = executable.resolve()
    try:
        executable.relative_to(manifest.parent.resolve())
    except ValueError:
        pass
    else:
        raise ValueError("Candidate-supplied OpenSSL cannot authenticate its own package")
    if hashlib.sha256(key).hexdigest() != expected_key_sha256:
        raise ValueError("Release publisher key differs from the independent fingerprint")
    # Verify these exact bytes, not a re-serialized JSON object. Candidate fields
    # are used only after signature verification. No shell or candidate code runs.
    # The candidate directory can change. Give OpenSSL private snapshots of all
    # three inputs and parse the same manifest bytes that were authenticated.
    with tempfile.TemporaryDirectory(prefix="decfit-release-auth-") as directory:
        snapshot = Path(directory)
        for name, contents in (("key.pem", key), ("manifest", manifest_bytes), ("signature", signature_bytes)):
            (snapshot / name).write_bytes(contents)
        result = subprocess.run([str(executable), "dgst", "-sha256", "-verify", str(snapshot / "key.pem"),
                                 "-signature", str(snapshot / "signature"), str(snapshot / "manifest")],
                                capture_output=True, timeout=30, check=False)
    if result.returncode != 0:
        raise ValueError("Release manifest signature is invalid")
    value = formal_metadata_json(manifest_bytes)
    if value.get("source_commit") != expected_source or value.get("source_dirty") is not False:
        raise ValueError("Signed release source is not the expected clean source")
    return value


def verify_authenticated_package(manifest, signature, public_key, key_sha256, source, openssl="openssl"):
    signed = verify_signature(manifest, signature, public_key, key_sha256, source, openssl)
    return verify_package_manifest(manifest.parent, signed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package-manifest", type=Path, required=True)
    parser.add_argument("--signature", type=Path, required=True)
    parser.add_argument("--trusted-public-key", type=Path, required=True)
    parser.add_argument("--trusted-key-sha256", required=True)
    parser.add_argument("--expected-source", required=True)
    parser.add_argument("--openssl", type=Path, help="Trusted absolute maintainer executable outside the candidate directory")
    args = parser.parse_args()
    _, _, count = verify_authenticated_package(args.package_manifest, args.signature, args.trusted_public_key,
                                              args.trusted_key_sha256, args.expected_source, str(args.openssl) if args.openssl else "openssl")
    print(json.dumps({"publisher_signature": "verified", "source": args.expected_source,
                      "verified_files": count,
                      "scope": "authenticated candidate; platform signing, target acceptance and publication are separate"}))


if __name__ == "__main__":
    main()
