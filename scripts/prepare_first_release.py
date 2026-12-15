"""Verify local release candidates and write a draft manifest. Do not publish."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import tarfile
import zipfile
from release_common import (ROOT, sha, version, security_inventory_inputs, source_files_digest,
                            ONNX_MANIFEST, ONNX_PROFILE, onnx_target)
import compiled_source
from regular_input import read_regular, verified_archive, ArchiveBudget, MAX_ARCHIVE_MEMBERS, MAX_EXPANDED_BYTES, MAX_IDENTITY_BYTES, MAX_MANIFEST_BYTES

MAX_WINDOWS_SIGNATURE_BYTES = 16384  # package_windows.ps1 and install_windows.ps1


def audit_package_paths(files, budget=None, *, verified_macos_onnx=None):
    """Account outer payload and nested wheel payload in one admission budget."""
    if budget is None:
        budget = ArchiveBudget(MAX_ARCHIVE_MEMBERS, MAX_EXPANDED_BYTES)
        for data in files.values():
            budget.reserve(len(data))
    pattern = re.compile(rb"(?:/Users/|/home/)[^/\x00\n\r]{1,128}/|[A-Za-z]:\\Users\\[^\\\x00\n\r]{1,128}\\")
    for name, data in files.items():
        # The source-pinned Microsoft NuGet dylib contains the public vendor
        # CI path. The formal platform check must admit the exact bytes first.
        if any(name != verified_macos_onnx or not data.startswith(b"/Users/cloudtest/vss/_work/", match.start())
               for match in pattern.finditer(data)):
            raise ValueError("Package retains a private build path: " + name)
        if name.endswith(".whl"):
            with zipfile.ZipFile(io.BytesIO(data)) as wheel:
                entries = wheel.infolist()
                for member in entries:
                    budget.reserve(member.file_size)
                for member in entries:
                    if member.is_dir():
                        if member.file_size:
                            raise ValueError("Wheel directory has a payload")
                        continue
                    with wheel.open(member) as handle:
                        payload = budget.read(handle, member.file_size)
                    if pattern.search(payload):
                        raise ValueError("Bundled native archive retains a private build path: " + member.filename)

def metadata_bytes(data):
    if len(data) > MAX_IDENTITY_BYTES:
        raise ValueError("Package metadata exceeds the size limit")
    return data



def safe_name(name):
    if "\\" in name or not re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*/?", name):
        return False
    return all(part not in (".", "..") for part in name.rstrip("/").split("/"))


def verify_archive_paths(entries, platform):
    """Reject collisions and non-directory parents before payload reads."""
    kinds, spellings = {}, {}
    insensitive = platform in ("windows", "macos")
    reserved = {"con", "prn", "aux", "nul"} | {prefix + str(n) for prefix in ("com", "lpt") for n in range(1, 10)}
    for name, directory in entries:
        if not safe_name(name):
            raise ValueError("Unsafe archive path")
        parts = name.rstrip("/").split("/")
        if platform == "windows":
            for part in parts:
                if part.endswith((".", " ")) or part.split(".", 1)[0].lower() in reserved:
                    raise ValueError("Archive component is not portable to Windows")
        key = tuple(part.lower() if insensitive else part for part in parts)
        if key in kinds:
            raise ValueError("Duplicate archive path or file/directory collision")
        kinds[key] = directory
        if insensitive:
            for length in range(1, len(parts) + 1):
                prefix = key[:length]
                spelling = tuple(parts[:length])
                if prefix in spellings and spellings[prefix] != spelling:
                    raise ValueError("Archive has a canonical component alias")
                spellings[prefix] = spelling
    # Same structural rule as the fixed Linux auditor. Inspect the full table,
    # so a file inserted after its descendants cannot evade this check.
    for key in kinds:
        for length in range(1, len(key)):
            if kinds.get(key[:length]) is False:
                raise ValueError("Archive member has a non-directory parent")


def require_schema_one(document, label):
    if not isinstance(document, dict) or type(document.get("schema_version")) is not int or document["schema_version"] != 1:
        raise ValueError(label + " schema is invalid")


def formal_metadata_json(data):
    def unique_fields(pairs):
        result = {}
        for name, value in pairs:
            if name in result:
                raise ValueError("Package metadata repeats a JSON field: " + name)
            result[name] = value
        return result

    return json.loads(data.decode("utf-8-sig"), object_pairs_hook=unique_fields)


def verify_source_metadata(document):
    """Formal source fields describe a real commit and an explicit dirty state."""
    commit = document.get("source_commit")
    if not isinstance(commit, str) or not re.fullmatch(r"[0-9a-f]{40}", commit) or commit == "0" * 40:
        raise ValueError("Formal source_commit must be a nonzero 40-character lowercase hexadecimal commit")
    if type(document.get("source_dirty")) is not bool:
        raise ValueError("Formal source_dirty must be an explicit boolean")


def verify_security_inventory(files, identity, manifest):
    name = "security-inventory.json"
    hashes = (identity.get("security_inventory_sha256"), manifest.get("security_inventory_sha256"))
    if name not in files or any(not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value) for value in hashes):
        raise ValueError("Security inventory identity is missing or invalid")
    digest = hashlib.sha256(files[name]).hexdigest()
    if any(value != digest for value in hashes):
        raise ValueError("Security inventory identity differs")
    document = json.loads(metadata_bytes(files[name]).decode("utf-8-sig"))
    require_schema_one(document, "Security inventory")
    verify_source_metadata(document)
    if not document.get("scope"):
        raise ValueError("Security inventory schema/scope is invalid")
    if any(document.get(key) != identity.get(key) for key in ("source_commit", "source_dirty")):
        raise ValueError("Security inventory source identity differs")
    if document.get("source_files_sha256") != source_files_digest(identity["source_files"]):
        raise ValueError("Security inventory source files differ")
    inventory = document.get("inventory", {})
    require_schema_one(inventory, "Security input inventory")
    if not inventory.get("scope"):
        raise ValueError("Security input inventory schema/scope is invalid")
    inputs = document.get("input_files", {})
    if not isinstance(inputs, dict) or set(inputs) != set(security_inventory_inputs(inventory)):
        raise ValueError("Security inventory input set differs")
    for path, value in inputs.items():
        if not safe_name(path) or not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value) or identity["source_files"].get(path) != value:
            raise ValueError("Security inventory input is not bound to package source")
    for row in inventory["asset_manifests"]:
        if row.get("sha256") != inputs.get(row["path"]):
            raise ValueError("Security asset manifest identity differs")


def verify_platform_package(files, identity, manifest, modes):
    """Check formal package contents against the trusted verifier source tree.

    A candidate's complete checksum list cannot define its own minimum payload
    or runtime pins. The reviewed verifier checkout supplies those identities;
    the candidate source map must also bind each copied source input to them.
    This check does not execute the CLI, installers, wheels or native libraries.
    """
    source_files = identity.get("source_files")
    if not isinstance(source_files, dict):
        raise ValueError("Formal package source file map is missing")

    def pinned_file(name, size, digest):
        if name not in files:
            raise ValueError("Complete platform package is required: " + name)
        if len(files[name]) != size or hashlib.sha256(files[name]).hexdigest() != digest:
            raise ValueError("Required platform file identity differs: " + name)

    def checked_source(source):
        data = read_regular(ROOT / source, MAX_IDENTITY_BYTES)
        digest = hashlib.sha256(data).hexdigest()
        if source_files.get(source) != digest:
            raise ValueError("Required platform source differs from trusted verifier source: " + source)
        return data, digest

    def copied_source(name, source=None):
        data, digest = checked_source(source or name)
        pinned_file(name, len(data), digest)
        return data

    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        copied_source(name)
    licenses = sorted(path for path in (ROOT / "licenses").rglob("*") if path.is_file())
    if not licenses:
        raise ValueError("Trusted release license inputs are missing")
    for path in licenses:
        copied_source(path.relative_to(ROOT).as_posix())

    platform = manifest["platform"]
    onnx_root = ((Path() if platform == "windows" else Path("bin")) / ONNX_PROFILE).as_posix()
    onnx_manifest, _ = checked_source(ONNX_MANIFEST)
    target = onnx_target(json.loads(onnx_manifest), platform)
    onnx_files = target["files"]
    for relative, pinned in onnx_files.items():
        pinned_file(f"{onnx_root}/{relative}", pinned["size"], pinned["sha256"])
    runtime_layouts = {onnx_root: {f"{onnx_root}/{name}" for name in onnx_files}}
    if platform in ("macos", "linux"):
        runtime_layouts["share/decfit/runtimes"] = set()
    readme = "README-Windows.txt" if platform == "windows" else "README.txt"
    if not files.get(readme):
        raise ValueError("Complete platform package is required: " + readme)
    if platform in ("macos", "linux"):
        if any(mode & 0o6000 for mode in modes.values()):
            raise ValueError("Formal POSIX package must not contain setuid or setgid members")
        for name in ("install.sh", "uninstall-cli.sh"):
            copied_source(name, "packaging/" + name)
        for name in ("bin/decfit", "install.sh", "uninstall-cli.sh"):
            if not modes.get(name, 0) & 0o100:
                raise ValueError("Required platform file is not owner-executable: " + name)
    if platform == "macos":
        prefix = "share/decfit/runtimes/llama.cpp/"
        source = "assets/macos/llama-" + manifest["architecture"] + "-manifest.json"
        raw = copied_source(prefix + "manifest.json", source)
        fixed = json.loads(raw)
        if (manifest.get("runtime_manifest_sha256") != hashlib.sha256(raw).hexdigest() or
                manifest.get("runtime_archive_sha256") != fixed["archive_sha256"]):
            raise ValueError("Package native runtime identity differs from trusted source pin")
        runtime_layouts["share/decfit/runtimes"].add(prefix + "manifest.json")
    elif platform == "linux":
        copied_source("manifests/llama.json", "assets/linux/llama-cpu-manifest.json")
    elif platform == "windows":
        copied_source("install_windows.ps1", "scripts/install_windows.ps1")
        fixed = json.loads(copied_source("vcruntime-manifest.json", "assets/windows/vcruntime-manifest.json"))
        for name, value in fixed["files"].items():
            pinned_file(name, value["size"], value["sha256"])
            pinned_file("runtime-windows/" + name, value["size"], value["sha256"])
        if {name for name in files if name.startswith("runtime-windows/")} != {"runtime-windows/" + name for name in fixed["files"]}:
            raise ValueError("Bundled VC runtime file set differs from trusted layout")

    for runtime_root, runtime_files in runtime_layouts.items():
        def under_runtime_root(name):
            folded = name.rstrip("/").casefold()
            return folded == runtime_root or folded.startswith(runtime_root + "/")

        permitted = runtime_files | {
            parent.as_posix() for name in runtime_files for parent in Path(name).parents
            if under_runtime_root(parent.as_posix())
        }
        actual_files = {name for name in files if under_runtime_root(name)}
        actual_members = {name.rstrip("/") for name in modes if under_runtime_root(name)}
        if actual_files != runtime_files or not actual_members <= permitted:
            raise ValueError("Native runtime metadata file set differs from trusted layout; retired wheel payloads are not accepted")
    if platform == "macos" and target.get("library") in onnx_files:
        return f"{onnx_root}/{target['library']}"
    return None


def windows_package_inventory(data, manifest, identity):
    """Read the current Windows builder contract before its installer handoff."""
    if len(data) > MAX_MANIFEST_BYTES:
        raise ValueError("Windows package manifest exceeds the native installer size limit")

    def unique_fields(pairs):
        result, names = {}, set()
        for name, value in pairs:
            key = name.casefold()
            if key in names:
                raise ValueError("Windows package manifest repeats or aliases a JSON field")
            names.add(key)
            result[name] = value
        return result

    document = json.loads(metadata_bytes(data).decode("utf-8-sig"), object_pairs_hook=unique_fields)
    require_schema_one(document, "Windows package manifest")
    for key in ("version", "platform", "architecture"):
        if document.get(key) != manifest[key] or document.get(key) != identity[key]:
            raise ValueError("Windows package manifest field differs: " + key)
    if document.get("type") != "release-candidate":
        raise ValueError("Windows package manifest type differs from the current builder")
    inventory = document.get("files")
    if not isinstance(inventory, dict) or not inventory:
        raise ValueError("Windows package file inventory must be a nonempty object")
    for name, value in inventory.items():
        if not safe_name(name) or name.endswith("/") or name.lower() in ("package-manifest.json", "package-manifest.sig"):
            raise ValueError("Invalid Windows package inventory path")
        if not isinstance(value, dict) or type(value.get("size")) is not int or value["size"] < 0:
            raise ValueError("Windows package file size must be a nonnegative integer")
        digest = value.get("sha256")
        if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError("Windows package file SHA-256 is invalid")
    verify_archive_paths([(name, False) for name in inventory], "windows")
    return inventory


def verify_admitted_files(files, manifest, modes, *, budget=None):
    """Validate already-admitted bytes; callers must first bound/read a snapshot.

    Archive and directory callers share the exact checksum, identity, source,
    inventory, platform and nested-archive checks below. A supplied budget must
    already include every outer file and directory and is reused for wheels.
    """
    identity_bytes = files["build-identity.json"]
    if hashlib.sha256(identity_bytes).hexdigest() != manifest["build_identity_sha256"]:
        raise ValueError("Build identity differs")
    if len(identity_bytes) > MAX_IDENTITY_BYTES:
        raise ValueError("Build identity exceeds the metadata size limit")
    identity = formal_metadata_json(identity_bytes)
    require_schema_one(identity, "Build identity")
    verify_source_metadata(identity)
    verify_source_metadata(manifest)
    for key in ("version", "platform", "architecture", "source_commit", "binary_sha256", "source_dirty"):
        if identity.get(key) != manifest.get(key):
            raise ValueError("Build identity field differs: " + key)
    binary_name = "decfit.exe" if manifest["platform"] == "windows" else "bin/decfit"
    if hashlib.sha256(files[binary_name]).hexdigest() != manifest["binary_sha256"]:
        raise ValueError("CLI identity differs")
    if manifest["platform"] == "windows":
        inventory = windows_package_inventory(files["package-manifest.json"], manifest, identity)
        expected = {path: value["sha256"] for path, value in inventory.items()}
        for path, value in inventory.items():
            if path not in files:
                raise ValueError("Package has missing or extra files")
            if len(files[path]) != value["size"]:
                raise ValueError("Package file size differs")
        inventory_name = "package-manifest.json"
    else:
        inventory_name = "SHA256SUMS"
        expected = {}
        for line in files[inventory_name].decode().splitlines():
            match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
            if not match or not safe_name(match[2]) or match[2] in expected:
                raise ValueError("Invalid or duplicate checksum entry")
            expected[match[2]] = match[1]
    if hashlib.sha256(files[inventory_name]).hexdigest() != manifest["checksums_sha256"]:
        raise ValueError("Checksum inventory differs")
    sidecars = {inventory_name}
    if manifest["platform"] == "windows" and "package-manifest.sig" in files:
        if not 1 <= len(files["package-manifest.sig"]) <= MAX_WINDOWS_SIGNATURE_BYTES:
            raise ValueError("Windows publisher signature sidecar size must be from 1 to 16384 bytes")
        if hashlib.sha256(files["package-manifest.sig"]).hexdigest() != manifest.get("publisher_manifest_signature_sha256"):
            raise ValueError("Windows publisher signature sidecar identity differs")
        sidecars.add("package-manifest.sig")
    elif "publisher_manifest_signature_sha256" in manifest:
        raise ValueError("Windows publisher signature sidecar is missing")
    if set(files) != set(expected) | sidecars:
        raise ValueError("Package has missing or extra files")
    for path, digest in expected.items():
        if not safe_name(path) or hashlib.sha256(files[path]).hexdigest() != digest:
            raise ValueError("Package file integrity differs")
    verify_security_inventory(files, identity, manifest)
    verified_macos_onnx = verify_platform_package(files, identity, manifest, modes)
    if "compiled_build" not in identity:
        raise ValueError("Formal package needs a compiled source record; rebuild and repackage the CLI")
    compiled_source.verify(files[binary_name], identity, ROOT)
    try:
        audit_package_paths(files, budget, verified_macos_onnx=verified_macos_onnx)
    except zipfile.BadZipFile as error:
        raise ValueError("Bundled native archive is not a valid ZIP") from error
    return manifest, identity, len(files)


def verify_mac_directory(files, modes, *, budget=None):
    """Check a private Mac snapshot before signing; no caller-made outer policy.

    The directory has no external archive manifest. Derive that internal
    consistency contract from its bounded identity/checksums and the verifier's
    own fixed native distribution pin, then use the same validator as formal archives.
    """
    if "build-identity.json" not in files or "SHA256SUMS" not in files:
        raise ValueError("A complete Mac package and build identity are required")
    raw = metadata_bytes(files["build-identity.json"])
    identity = formal_metadata_json(raw)
    require_schema_one(identity, "Mac build identity")
    if identity.get("version") != version():
        raise ValueError("Package version differs")
    verify_source_metadata(identity)
    if identity["source_dirty"] is not False:
        raise ValueError("Signing requires an exact clean source identity")
    if identity.get("platform") != "macos" or identity.get("architecture") != "aarch64":
        raise ValueError("Signing requires a macOS aarch64 package")
    runtime_raw = (ROOT / "assets/macos/llama-aarch64-manifest.json").read_bytes()
    fixed = json.loads(runtime_raw)
    contract = {key: identity.get(key) for key in ("version", "platform", "architecture", "source_commit", "source_dirty", "binary_sha256", "security_inventory_sha256")}
    contract.update(schema_version=1, build_identity_sha256=hashlib.sha256(raw).hexdigest(),
                    checksums_sha256=hashlib.sha256(files["SHA256SUMS"]).hexdigest(),
                    runtime_manifest_sha256=hashlib.sha256(runtime_raw).hexdigest(), runtime_archive_sha256=fixed["archive_sha256"])
    _, checked, count = verify_admitted_files(files, contract, modes, budget=budget)
    return checked, count


def verify_package(manifest_path):
    """Verify a complete candidate and its source-bound platform payload."""
    manifest = formal_metadata_json(read_regular(manifest_path, MAX_MANIFEST_BYTES))
    return verify_package_manifest(manifest_path.parent, manifest)


def verify_package_manifest(directory, manifest):
    """Check a loaded manifest and parse one verified archive snapshot."""
    require_schema_one(manifest, "Package")
    if manifest.get("version") != version():
        raise ValueError("Package version differs")
    architectures = {"macos": "aarch64", "windows": "x86_64", "linux": "x86_64"}
    if architectures.get(manifest.get("platform")) != manifest.get("architecture"):
        raise ValueError("Package platform/architecture is not supported")
    name = manifest.get("archive")
    if not isinstance(name, str) or not safe_name(name) or Path(name).name != name:
        raise ValueError("Archive must be a relative file name")
    archive = directory / name
    size = manifest.get("size")
    if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
        raise ValueError("Package archive size is invalid")
    root = manifest["bundle"]
    if not safe_name(root) or "/" in root:
        raise ValueError("Package root is invalid")
    files, modes = {}, {}
    budget = ArchiveBudget(MAX_ARCHIVE_MEMBERS, MAX_EXPANDED_BYTES)
    with verified_archive(archive, size, manifest["sha256"]) as admitted:
        if name.endswith(".tar.gz"):
            with tarfile.open(fileobj=admitted, mode="r:*") as source:
                members = []
                paths = []
                for member in source:
                    if not safe_name(member.name) or not (member.name == root or member.name.startswith(root + "/")):
                        raise ValueError("Archive member is outside package")
                    if not (member.isfile() or member.isdir()):
                        raise ValueError("Archive links or special files are not supported")
                    paths.append((member.name, member.isdir()))
                    modes[member.name[len(root):].lstrip("/")] = member.mode
                    budget.reserve(member.size)
                    if member.isdir() and member.size:
                        raise ValueError("Archive directory has a payload")
                    if member.isfile():
                        relative = member.name[len(root) + 1:]
                        if relative in files:
                            raise ValueError("Duplicate archive file")
                        files[relative] = None
                        members.append((relative, member))
                verify_archive_paths(paths, manifest["platform"])
                for relative, member in members:
                    with source.extractfile(member) as handle:
                        files[relative] = budget.read(handle, member.size)
        elif name.endswith(".zip"):
            with zipfile.ZipFile(admitted) as source:
                members = source.infolist()
                paths = []
                for member in members:
                    if not safe_name(member.filename) or not member.filename.startswith(root + "/"):
                        raise ValueError("Archive member is outside package")
                    kind = (member.external_attr >> 16) & 0o170000
                    if kind not in (0, 0o100000, 0o040000):
                        raise ValueError("Archive links or special files are not supported")
                    # Python's is_dir() uses only the trailing slash. Extractors
                    # can also use Unix type or DOS directory bits, so every
                    # explicit type must agree before any payload is read.
                    directory = member.is_dir()
                    if ((kind and (kind == 0o040000) != directory) or
                            (member.external_attr & 0x10 and not directory)):
                        raise ValueError("ZIP file/directory declarations disagree")
                    paths.append((member.filename, directory))
                    # Only Unix ZIP attributes establish POSIX permission bits.
                    modes[member.filename[len(root):].lstrip("/")] = member.external_attr >> 16 if member.create_system == 3 else 0
                    budget.reserve(member.file_size)
                    if member.is_dir() and member.file_size:
                        raise ValueError("Archive directory has a payload")
                    if not member.is_dir():
                        relative = member.filename[len(root) + 1:]
                        if relative in files:
                            raise ValueError("Duplicate archive file")
                        files[relative] = None
                verify_archive_paths(paths, manifest["platform"])
                for member in members:
                    if not member.is_dir():
                        relative = member.filename[len(root) + 1:]
                        with source.open(member) as handle:
                            files[relative] = budget.read(handle, member.file_size)
        else:
            raise ValueError("Archive format is not supported")
    return verify_admitted_files(files, manifest, modes, budget=budget)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package-manifest", action="append", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--require-authenticity", action="store_true",
                        help="Require authenticated publisher manifests; target/platform acceptance remains separate")
    parser.add_argument("--signature", action="append", type=Path,
                        help="Detached signature for each package manifest, in the same order")
    parser.add_argument("--trusted-public-key", type=Path)
    parser.add_argument("--trusted-key-sha256")
    parser.add_argument("--expected-source")
    parser.add_argument("--openssl", type=Path, help="Trusted absolute maintainer executable outside candidate directories")
    args = parser.parse_args()
    trust_arguments = (args.signature, args.trusted_public_key, args.trusted_key_sha256, args.expected_source)
    if args.require_authenticity:
        if not all(trust_arguments) or len(args.signature) != len(args.package_manifest):
            parser.error("Authenticated preparation requires one signature per manifest, an independent trusted key/fingerprint and the expected source")
    elif any(trust_arguments) or args.openssl:
        parser.error("Use --require-authenticity to apply release trust inputs")
    packages = {}
    identities = []
    for index, path in enumerate(args.package_manifest):
        if args.require_authenticity:
            from verify_release import verify_authenticated_package
            manifest, identity, count = verify_authenticated_package(
                path, args.signature[index], args.trusted_public_key,
                args.trusted_key_sha256, args.expected_source, str(args.openssl) if args.openssl else "openssl")
        else:
            manifest, identity, count = verify_package(path)
        key = manifest["platform"]
        if key in packages:
            parser.error("Duplicate platform package")
        packages[key] = dict(manifest, verified_file_count=count)
        identities.append(identity)
    if len({identity["source_commit"] for identity in identities}) != 1:
        parser.error("Packages do not share a source commit")
    if len({json.dumps(identity["source_files"], sort_keys=True) for identity in identities}) != 1:
        parser.error("Packages do not share exact source files")
    missing = sorted({"macos", "windows", "linux"} - packages.keys())
    blockers = ["missing platform package: " + name for name in missing]
    if any(identity["source_dirty"] for identity in identities):
        blockers.append("one or more package build sources are dirty")
    blockers += ["applicable publisher and platform-signing checks for each selected distribution entry",
                 "clean-system and declared hardware acceptance", "independent new-user testing",
                 "downloaded-entry acceptance for each selected distribution channel", "human authorization to publish"]
    result = dict(schema_version=1, version=version(), source_commit=identities[0]["source_commit"],
                  packages=packages, complete_package_set=not missing,
                  publisher_authenticity="verified" if args.require_authenticity else "not_checked",
                  publication_ready=False, status="local draft; not published", blockers=blockers)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"version": version(), "verified_packages": sorted(packages),
                      "publication_ready": False, "blockers": blockers}, indent=2))


if __name__ == "__main__":
    main()
