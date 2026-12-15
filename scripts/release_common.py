"""Read release identity and write complete, repeatable POSIX packages."""
from contextlib import contextmanager
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import stat
import shutil
import tempfile
import tarfile
import zipfile
import maintainer_git
from regular_input import hash_regular, read_json, read_regular, verified_archive, MAX_IDENTITY_BYTES, MAX_EXPANDED_BYTES
import compiled_source

ROOT = Path(__file__).resolve().parent.parent
SOURCE_ROOTS = ("src", "assets", "scripts", "packaging", "licenses", ".cargo")
ROOT_INPUTS = ("Cargo.toml", "Cargo.lock", "LICENSE", "THIRD_PARTY_NOTICES.md",
               "build.rs", "product-source-inputs.json", "rust-toolchain", "rust-toolchain.toml")
ONNX_MANIFEST = "assets/onnx/runtime-manifest.json"
ONNX_PROFILE = Path("runtimes/onnx")


def sha(path):
    return hash_regular(path)


def onnx_target(manifest, platform):
    architecture = {"macos": "aarch64", "linux": "x86_64", "windows": "x86_64"}[platform]
    if manifest["schema_version"] != 1:
        raise ValueError("ONNX Runtime manifest schema differs")
    return manifest["targets"][f"{platform}-{architecture}"]


@contextmanager
def verified_onnx_profile(path, platform):
    """Read the target files from the exact official NuGet CPU package."""
    manifest = read_json(ROOT / ONNX_MANIFEST)
    target = onnx_target(manifest, platform)
    with verified_archive(path, manifest["archive_size"], manifest["archive_sha256"]) as verified:
        with zipfile.ZipFile(verified) as archive, tempfile.TemporaryDirectory() as staging:
            root = Path(staging)
            for relative, pinned in target["files"].items():
                if not re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*", relative) or any(
                    part in (".", "..") for part in relative.split("/")
                ):
                    raise ValueError("Invalid ONNX Runtime profile path")
                member = pinned["member"]
                matches = [entry for entry in archive.infolist() if entry.filename == member]
                if len(matches) != 1 or matches[0].is_dir() or matches[0].file_size != pinned["size"]:
                    raise ValueError("Missing, duplicate, or wrong-sized NuGet member: " + member)
                destination = root / relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                with archive.open(matches[0]) as source, destination.open("xb") as output:
                    shutil.copyfileobj(source, output, 1024 * 1024)
                if destination.stat().st_size != pinned["size"] or sha(destination) != pinned["sha256"]:
                    raise ValueError("ONNX Runtime member identity differs: " + member)
            yield root


def copy_onnx_profile(cli_directory, prepared):
    """Put the verified profile beside the CLI on each target."""
    shutil.copytree(prepared, cli_directory / ONNX_PROFILE)


def source_files_digest(files):
    return hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def security_inventory_inputs(inventory):
    return sorted({source for row in inventory["components"] for source in row["sources"]} |
                  {row["path"] for row in inventory["asset_manifests"]})


def write_security_inventory(output, identity):
    """Bind the deterministic maintainer input inventory to the package source."""
    from component_inventory import inventory
    inputs = inventory(ROOT)
    files = {}
    for name in security_inventory_inputs(inputs):
        if not re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*", name) or any(p in (".", "..") for p in name.split("/")):
            raise ValueError("Unsafe security inventory source path")
        path = ROOT / name
        ancestor = path
        while ancestor != ROOT:
            if ancestor.is_symlink():
                raise ValueError("Security inventory source must not follow links")
            ancestor = ancestor.parent
        digest = sha(path)
        if identity["source_files"].get(name) != digest:
            raise ValueError("Security inventory differs from package source identity: " + name)
        files[name] = digest
    document = dict(schema_version=1,
                    scope="Pinned maintainer input inventory; not a recursive native SBOM or proof that every input ships",
                    source_commit=identity["source_commit"], source_dirty=identity["source_dirty"],
                    source_files_sha256=source_files_digest(identity["source_files"]),
                    input_files=files, inventory=inputs)
    Path(output).write_text(json.dumps(document, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    return sha(output)


def version():
    package = (ROOT / "Cargo.toml").read_text().split("[package]", 1)[1].split("\n[", 1)[0]
    value = re.search(r'^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?)"', package, re.M)
    if not value:
        raise ValueError("Cargo package version is missing")
    return value.group(1)


def executed_cli_path(entry):
    """Read the executable identity behind our owned Linux store launcher."""
    entry = Path(entry).resolve()
    store = entry.parent.parent
    marker = store / ".decfit-cli-owned"
    if entry.name == "decfit" and marker.is_file() and marker.read_text().strip() == "DecFit CLI store v2":
        active = (store / ".decfit-cli-state").read_text().splitlines()[0]
        if not re.fullmatch(r"[0-9a-f]{64}", active):
            raise ValueError("Installed CLI generation identity is invalid")
        return (store / "generations" / active / "bin/decfit").resolve(strict=True)
    return entry


def frozen_source_origin(files):
    """An exported tree must not inherit the enclosing checkout's Git identity."""
    inventory = ROOT / "frozen-source-files.json"
    if not inventory.exists():
        return None
    origin = read_json(ROOT / "frozen-source-origin.json")
    if not re.fullmatch(r"[0-9a-f]{40}", origin.get("base_commit", "")):
        raise ValueError("Frozen source base commit is invalid")
    if sha(inventory) != origin.get("source_files_manifest_sha256"):
        raise ValueError("Frozen source inventory identity differs")
    expected = read_json(inventory, MAX_IDENTITY_BYTES)
    for name, digest in expected.items():
        if not re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*", name) or any(p in (".", "..") for p in name.split("/")):
            raise ValueError("Frozen source path is unsafe")
        path = ROOT / name
        ancestor = path
        while ancestor != ROOT:
            if ancestor.is_symlink():
                raise ValueError("Frozen source must not follow links")
            ancestor = ancestor.parent
        if sha(path) != digest:
            raise ValueError("Frozen source bytes differ: " + name)
    if not all(expected.get(name) == digest for name, digest in files.items()):
        raise ValueError("Frozen source omits package source inputs")
    return dict(source_commit=origin["base_commit"], source_dirty=True,
                source_snapshot_sha256=sha(inventory),
                source_identity_scope="verified exported working-tree snapshot; source_commit identifies its base only")


def collect_source_files():
    files = {}
    def kind(path):
        metadata = path.lstat()
        if stat.S_ISLNK(metadata.st_mode) or getattr(metadata, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400):
            raise ValueError("Source identity must not follow a symbolic link or reparse point: " + str(path.relative_to(ROOT)))
        if not (stat.S_ISREG(metadata.st_mode) or stat.S_ISDIR(metadata.st_mode)):
            raise ValueError("Source identity does not support special files")
        return metadata.st_mode
    if not stat.S_ISDIR(kind(ROOT)):
        raise ValueError("Source root must be a directory")
    for folder in SOURCE_ROOTS:
        directory = ROOT / folder
        try:
            mode = kind(directory)
        except FileNotFoundError:
            continue
        if not stat.S_ISDIR(mode):
            raise ValueError("Source input root must be a directory: " + folder)
        def failed_walk(error):
            raise error
        for parent, directories, names in os.walk(directory, followlinks=False, onerror=failed_walk):
            for name in list(directories):
                kind(Path(parent) / name)  # Check directory links before descent or metadata exclusion.
                if name == ".git":
                    raise ValueError("Source input contains an unsupported nested Git repository")
            for name in sorted(names):
                path = Path(parent) / name
                mode = kind(path)
                if not stat.S_ISREG(mode):
                    raise ValueError("Source input must be a regular file")
                if name == ".DS_Store" or (name.endswith(".pyc") and "__pycache__" in path.relative_to(ROOT).parts):
                    continue
                if name.startswith("._"):
                    with path.open("rb") as handle:
                        if handle.read(4) == b"\x00\x05\x16\x07":
                            continue
                files[path.relative_to(ROOT).as_posix()] = sha(path)
    for name in ("Cargo.toml", "Cargo.lock", "LICENSE", "THIRD_PARTY_NOTICES.md"):
        if not stat.S_ISREG(kind(ROOT / name)):
            raise ValueError("Root source input must be a regular file")
        files[name] = sha(ROOT / name)
    for name in ("build.rs", "product-source-inputs.json", "rust-toolchain", "rust-toolchain.toml"):
        path = ROOT / name
        try:
            mode = kind(path)
        except FileNotFoundError:
            continue
        if not stat.S_ISREG(mode):
            raise ValueError("Root source input must be a regular file")
        files[name] = sha(path)
    return dict(sorted(files.items()))


def source_origin(files):
    if files != collect_source_files():
        raise ValueError("Source input map is incomplete or changed during identity collection")
    origin = frozen_source_origin(files)
    if origin is not None:
        return origin
    base = maintainer_git.command(ROOT, [])
    environment = maintainer_git.environment()
    def output(arguments, **kwargs):
        return subprocess.check_output([*base, *arguments], env=environment, **kwargs)
    top = Path(output(["rev-parse", "--show-toplevel"], text=True).strip()).resolve()
    if top != ROOT.resolve():
        raise ValueError("Exported source needs a verified frozen source inventory")
    commit = output(["rev-parse", "HEAD"], text=True).strip()
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Source commit identity is invalid")
    dirty = bool(output(["status", "--porcelain", "--untracked-files=no"]).strip())
    expected = {}
    for entry in output(["ls-tree", "-rz", "--full-tree", commit]).split(b"\0"):
        if entry:
            metadata, name = entry.split(b"\t", 1)
            mode, kind, object_id = metadata.split(b" ")
            decoded = os.fsdecode(name)
            if (decoded.split("/", 1)[0] in SOURCE_ROOTS or decoded in ROOT_INPUTS) and (kind != b"blob" or mode not in (b"100644", b"100755")):
                raise ValueError("Source Git tree contains an unsupported link or submodule: " + decoded)
            if kind == b"blob" and mode in (b"100644", b"100755"):
                expected[decoded] = object_id
    # Checking actual included inputs catches untracked *and ignored* source.
    # Do not let status skip-worktree/assume-unchanged flags hide changed bytes.
    if not set(files) <= expected.keys():
        dirty = True
    for name in expected.keys() - files.keys():
        path = Path(name)
        included = path.parts[0] in SOURCE_ROOTS or name in ROOT_INPUTS
        metadata = path.name == ".DS_Store" or (path.suffix == ".pyc" and "__pycache__" in path.parts)
        if included and not metadata:
            actual = ROOT / path
            if path.name.startswith("._") and actual.is_file():
                with actual.open("rb") as handle:
                    metadata = handle.read(4) == b"\x00\x05\x16\x07"
            if not metadata:
                dirty = True
    if not dirty:
        objects = sorted({expected[name] for name in files})
        contents = output(["cat-file", "--batch"], input=b"\n".join(objects) + b"\n")
        offset, digests = 0, {}
        for object_id in objects:
            end = contents.index(b"\n", offset)
            actual, kind, size = contents[offset:end].split(b" ")
            size = int(size)
            offset = end + 1
            if actual != object_id or kind != b"blob" or contents[offset + size:offset + size + 1] != b"\n":
                raise ValueError("Git source object identity is invalid")
            digests[object_id] = hashlib.sha256(contents[offset:offset + size]).hexdigest()
            offset += size + 1
        if offset != len(contents):
            raise ValueError("Git source object inventory is incomplete")
        dirty = any(digests[expected[name]] != digest for name, digest in files.items())
    if output(["rev-parse", "HEAD"], text=True).strip() != commit:
        raise ValueError("Source commit changed during identity collection")
    return dict(source_commit=commit, source_dirty=dirty)


def source_identity(binary, platform, architecture, dep_info=None):
    files = collect_source_files()
    origin = source_origin(files)
    binary_bytes = read_regular(binary, MAX_EXPANDED_BYTES)
    identity = dict(schema_version=1, version=version(), platform=platform, architecture=architecture,
                **origin, source_files=files,
                binary_sha256=hashlib.sha256(binary_bytes).hexdigest(), release_status="unsigned local release candidate")
    record = compiled_source.extract(binary_bytes)
    if record.get("schema_version") == 2:
        adjacent_dep_info = Path(binary).with_suffix(".d")
        sidecar = Path(str(binary) + ".compiler-inputs.json")
        if dep_info is not None or adjacent_dep_info.is_file():
            identity["compiler_inputs"] = compiled_source.compiler_inputs(binary_bytes, record, ROOT, dep_info or adjacent_dep_info)
        elif sidecar.is_file():
            identity["compiler_inputs"] = read_json(sidecar)
            compiled_source.verify_compiler_inputs(identity["compiler_inputs"], binary_bytes, record)
        else:
            raise ValueError("Target source v2 needs compiler dep-info or its binary-bound compiler-inputs sidecar; preserve build metadata when copying the binary")
    identity["compiled_build"] = compiled_source.verify(binary_bytes, identity, ROOT)
    if files != collect_source_files():
        raise ValueError("Source inputs changed during compiled identity collection")
    return identity


def finish_posix(bundle, identity, output, extra=None):
    identity = dict(identity)
    identity["security_inventory_sha256"] = write_security_inventory(bundle / "security-inventory.json", identity)
    (bundle / "build-identity.json").write_text(json.dumps(identity, indent=2) + "\n")
    files = {}
    for path in sorted(bundle.rglob("*")):
        if path.is_symlink():
            raise ValueError("A complete package must not contain symbolic links")
        if path.is_file() and path != bundle / "SHA256SUMS":
            name = path.relative_to(bundle).as_posix()
            if not re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*", name):
                raise ValueError("Package path is not supported: " + name)
            files[name] = sha(path)
    (bundle / "SHA256SUMS").write_text("".join(f"{digest}  {name}\n" for name, digest in files.items()))
    epoch = int(os.environ.get("SOURCE_DATE_EPOCH", "1791244800"))

    def fixed(info):
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        info.mtime = epoch
        info.mode = 0o755 if info.isdir() or info.name.endswith(("/bin/decfit", ".sh")) else 0o644
        return info

    archive = bundle.with_name(bundle.name + ".tar.gz")
    with archive.open("wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=epoch) as zipped:
            with tarfile.open(fileobj=zipped, mode="w", format=tarfile.PAX_FORMAT) as tar:
                tar.add(bundle, arcname=bundle.name, filter=fixed)
    result = dict(schema_version=1, version=version(), platform=identity["platform"],
                  architecture=identity["architecture"], source_commit=identity["source_commit"],
                  source_dirty=identity["source_dirty"], release_status=identity["release_status"],
                  archive=archive.name, bundle=bundle.name, size=archive.stat().st_size,
                  sha256=sha(archive), binary_sha256=identity["binary_sha256"],
                  build_identity_sha256=sha(bundle / "build-identity.json"),
                  security_inventory_sha256=identity["security_inventory_sha256"],
                  checksums_sha256=sha(bundle / "SHA256SUMS"))
    result.update(extra or {})
    for key in ("source_snapshot_sha256", "source_identity_scope"):
        if key in identity:
            result[key] = identity[key]
    (output / "package-manifest.json").write_text(json.dumps(result, indent=2) + "\n")
    (output / (archive.name + ".sha256")).write_text(f"{result['sha256']}  {archive.name}\n")
    return result
