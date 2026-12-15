"""Read a passive compiled-source record. This is not builder authentication."""
import hashlib
import json
from pathlib import Path
import re
import stat
from regular_input import read_regular

PREFIX = b"DECFIT_COMPILED_SOURCE_V1\0"
SUFFIX = b"\0DECFIT_COMPILED_SOURCE_END\0"
MAX_RECORD = 512 * 1024
HEX = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
RELEASE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?\Z")
COMPILER_POLICY = "assets/security/rust-toolchain.json"
TARGETS = {("macos", "aarch64"): "aarch64-apple-darwin", ("linux", "x86_64"): "x86_64-unknown-linux-gnu",
           ("windows", "x86_64"): "x86_64-pc-windows-msvc"}


def digest(files):
    return hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def safe(name):
    return isinstance(name, str) and re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*", name) and not any(p in (".", "..") for p in name.split("/"))


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("Compiled source record has duplicate JSON keys")
        result[key] = value
    return result


def collect_product_files(root, target=None):
    """Read v1 cross-platform inputs, or a declared v2 target closure.

    This is a conservative declaration before compilation, not dep-info.
    Keep complete source bytes, including inline tests and inactive cfg text.
    """
    root = Path(root)
    def checked(name):
        if not safe(name):
            raise ValueError("Unsafe product input path")
        path = root
        for part in name.split("/"):
            path /= part
            metadata = path.lstat()
            if stat.S_ISLNK(metadata.st_mode) or getattr(metadata, "st_file_attributes", 0) & 0x400:
                raise ValueError("Product input must not follow a link or reparse point")
        return path
    spec = json.loads(checked("product-source-inputs.json").read_bytes())
    if type(spec.get("schema_version")) is not int or spec["schema_version"] not in (1, 2):
        raise ValueError("Product source input scheme is invalid")
    keys = ("roots", "files", "optional_files", "exclude_subtrees")
    if any(not isinstance(spec.get(key), list) or not all(safe(name) for name in spec[key]) for key in keys):
        raise ValueError("Product source input paths are invalid")
    exclusions = list(spec["exclude_subtrees"])
    if target is not None and spec["schema_version"] == 2:
        targets = spec.get("target_exclude_subtrees")
        if (not isinstance(targets, dict) or any(not isinstance(k, str) or not isinstance(v, list)
                or not all(safe(name) for name in v) for k, v in targets.items())):
            raise ValueError("Target source input paths are invalid")
        exclusions += targets.get(target, [])
    result = {}
    def visit(name, explicit=False):
        path = checked(name)
        mode = path.lstat().st_mode
        if not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
            raise ValueError("Product input must be a regular file or directory")
        if explicit and not stat.S_ISREG(mode):
            raise ValueError("Explicit product input must be a regular file")
        if not explicit and any(name == item or name.startswith(item + "/") for item in exclusions):
            return
        if stat.S_ISDIR(mode):
            for child in sorted(path.iterdir()):
                if child.name == ".git":
                    raise ValueError("Nested Git input is unsupported")
                visit(name + "/" + child.name)
        else:
            data = path.read_bytes()
            if not explicit and (path.name == ".DS_Store" or (path.suffix == ".pyc" and "__pycache__" in path.parts) or (path.name.startswith("._") and data.startswith(b"\x00\x05\x16\x07"))):
                return
            result[name] = hashlib.sha256(data).hexdigest()
    entries = [(name, False) for name in spec["roots"]] + [(name, True) for name in spec["files"] + spec["optional_files"]]
    for name, explicit in entries:
        if (root / name).exists() or (root / name).is_symlink():
            visit(name, explicit)
        elif name not in spec["roots"] + spec["optional_files"]:
            raise ValueError("Required product input is missing: " + name)
    return dict(sorted(result.items()))


def extract(binary):
    """Inspect admitted bytes without executing a candidate CLI or native input."""
    start = binary.find(PREFIX)
    if start < 0:
        raise ValueError("CLI has no compiled source identity; rebuild the CLI")
    if binary.find(PREFIX, start + 1) >= 0:
        raise ValueError("CLI compiled source identity is ambiguous")
    size_at = start + len(PREFIX)
    if len(binary) < size_at + 4:
        raise ValueError("CLI compiled source frame is truncated")
    size = int.from_bytes(binary[size_at:size_at + 4], "big")
    end = size_at + 4 + size
    if not 1 <= size <= MAX_RECORD or binary[end:end + len(SUFFIX)] != SUFFIX:
        raise ValueError("CLI compiled source frame is invalid or too large")
    try:
        record = json.loads(binary[size_at + 4:end].decode("utf-8"), object_pairs_hook=unique_object)
    except (UnicodeError, json.JSONDecodeError) as error:
        raise ValueError("CLI compiled source JSON is invalid") from error
    return record


def rustc_identity(text):
    """Read only public fields from the compiler's bounded verbose version."""
    if not isinstance(text, str) or len(text) > 2048 or not re.fullmatch(r"[\x20-\x7e\n]+", text):
        raise ValueError("CLI compiled Rust compiler identity is invalid")
    lines = text.splitlines()
    first = re.fullmatch(r"rustc ([0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?)(?: \(([0-9a-f]{7,40}) ([0-9]{4}-[0-9]{2}-[0-9]{2})\))?", lines[0]) if lines else None
    fields = {}
    allowed = {"binary", "commit-hash", "commit-date", "host", "release", "LLVM version"}
    for line in lines[1:]:
        key, separator, value = line.partition(": ")
        if not separator or key not in allowed or key in fields:
            raise ValueError("CLI compiled Rust compiler fields are invalid")
        fields[key] = value
    release, commit, host = (fields.get(key) for key in ("release", "commit-hash", "host"))
    if (not first or release != first[1] or not isinstance(commit, str) or not COMMIT.fullmatch(commit)
            or commit == "0" * 40 or (first[2] and not commit.startswith(first[2]))
            or not isinstance(host, str) or not re.fullmatch(r"[A-Za-z0-9_.-]+", host)):
        raise ValueError("CLI compiled Rust compiler identity is invalid")
    if (fields.get("binary", "rustc") != "rustc"
            or ("commit-date" in fields and not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", fields["commit-date"]))
            or ("LLVM version" in fields and not re.fullmatch(r"[0-9]+(?:\.[0-9]+)*", fields["LLVM version"]))):
        raise ValueError("CLI compiled Rust compiler fields are invalid")
    return dict(release=release, commit_hash=commit, host=host)


def verify_compiler_policy(build, root, files):
    """Compare honest tool self-reports with source-bound release pins.

    This is not attestation of a malicious builder, compiler, or build cache.
    The package candidate is never run to obtain these fields.
    """
    if COMPILER_POLICY not in files:
        raise ValueError("Compiler policy is not bound to compiled product source")
    try:
        raw = read_regular(Path(root) / COMPILER_POLICY, 64 * 1024)
        policy = json.loads(raw, object_pairs_hook=unique_object)
    except (OSError, UnicodeError, json.JSONDecodeError) as error:
        raise ValueError("Fixed compiler policy is missing or invalid") from error
    if hashlib.sha256(raw).hexdigest() != files[COMPILER_POLICY]:
        raise ValueError("Fixed compiler policy changed during verification")
    if (not isinstance(policy, dict) or type(policy.get("schema_version")) is not int or policy["schema_version"] != 1
            or not isinstance(policy.get("version"), str) or not RELEASE.fullmatch(policy["version"])
            or any(not isinstance(policy.get(key), str) or not COMMIT.fullmatch(policy[key]) or policy[key] == "0" * 40
                   for key in ("source_commit", "cargo_source_commit"))
            or not isinstance(policy.get("targets"), dict) or set(policy["targets"]) != set(TARGETS.values())):
        raise ValueError("Fixed compiler policy is invalid")
    rustc = rustc_identity(build.get("rustc"))
    cargo = build.get("cargo")
    if (not isinstance(cargo, dict) or set(cargo) != {"release", "commit_hash", "host"}
            or not isinstance(cargo.get("release"), str) or not RELEASE.fullmatch(cargo["release"])
            or not isinstance(cargo.get("commit_hash"), str) or not COMMIT.fullmatch(cargo["commit_hash"])
            or cargo["commit_hash"] == "0" * 40 or not isinstance(cargo.get("host"), str)):
        raise ValueError("CLI compiled Cargo identity is missing or invalid")
    host, target = build.get("host"), build.get("target")
    if host not in policy["targets"] or target not in policy["targets"] or rustc["host"] != host or cargo["host"] != host:
        raise ValueError("CLI compiled toolchain host/target differs from compiler policy")
    for tool, actual, commit_key in (("rustc", rustc, "source_commit"), ("cargo", cargo, "cargo_source_commit")):
        if actual["release"] != policy["version"] or actual["commit_hash"] != policy[commit_key]:
            raise ValueError("CLI compiled " + tool + " release/commit differs from fixed compiler policy")
        # A permitted cross build uses tools for its host and std for its target.
        # Require coherent compiler pins in both admitted distribution entries.
        for triple in {host, target}:
            distribution = policy["targets"][triple]
            pin = distribution.get(tool) if isinstance(distribution, dict) else None
            if not isinstance(pin, dict) or pin.get("release") != actual["release"] or pin.get("source_commit") != actual["commit_hash"]:
                raise ValueError("Fixed compiler policy target tool identity is missing or inconsistent")


def verify(binary, identity, root):
    """Bind binary self-report to trusted product bytes and package origin."""
    record = extract(binary)
    if not isinstance(record, dict) or (record.get("schema_version"), record.get("contract")) not in (
            (1, "decfit-product-source-v1"), (2, "decfit-target-source-v2")) or type(record.get("schema_version")) is not int:
        raise ValueError("CLI compiled source contract is invalid")
    header = record.get("build")
    target = header.get("target") if isinstance(header, dict) else None
    if record["schema_version"] == 2 and record.get("source_scope") != "conservative-target-product":
        raise ValueError("CLI target source scope is invalid")
    if record.get("version") != identity.get("version"):
        raise ValueError("CLI compiled source version differs")
    expected = collect_product_files(root, target if record["schema_version"] == 2 else None)
    files = record.get("product_source_files")
    if not isinstance(files, dict) or not files or any(not safe(name) or not isinstance(value, str) or not HEX.fullmatch(value) for name, value in files.items()):
        raise ValueError("CLI compiled product source map is invalid")
    if files != expected or record.get("product_source_files_sha256") != digest(expected):
        raise ValueError("CLI compiled product source differs from current source; rebuild the CLI")
    if any(identity.get("source_files", {}).get(name) != value for name, value in expected.items()):
        raise ValueError("CLI compiled product source differs from package source inventory")
    origin = record.get("origin")
    exported = "source_snapshot_sha256" in identity
    wanted = dict(kind="verified-export" if exported else "git", source_commit=identity.get("source_commit"))
    if exported:
        wanted["source_snapshot_sha256"] = identity["source_snapshot_sha256"]
    commit = wanted["source_commit"]
    if not isinstance(commit, str) or not COMMIT.fullmatch(commit) or commit == "0" * 40:
        raise ValueError("Package source origin is invalid")
    if record["schema_version"] == 1 and origin != wanted:
        raise ValueError("CLI compiled source origin differs from declared package origin; rebuild the CLI")
    if record["schema_version"] == 2:
        # Build origin is an honest historical build claim. Package origin is
        # the current full snapshot. Equal target bytes can reuse the first
        # without pretending that it was built at the later fixture commit.
        kind = origin.get("kind") if isinstance(origin, dict) else None
        expected_keys = {"kind", "source_commit"} | ({"source_snapshot_sha256"} if kind == "verified-export" else set())
        if (kind not in ("git", "verified-export") or set(origin) != expected_keys
                or not COMMIT.fullmatch(str(origin.get("source_commit", ""))) or origin["source_commit"] == "0" * 40
                or (kind == "verified-export" and not HEX.fullmatch(str(origin.get("source_snapshot_sha256", ""))))):
            raise ValueError("CLI compiled source origin is invalid")
    if exported and (not isinstance(wanted["source_snapshot_sha256"], str) or not HEX.fullmatch(wanted["source_snapshot_sha256"])):
        raise ValueError("CLI compiled export receipt is invalid")
    build = record.get("build")
    if not isinstance(build, dict) or build.get("target") != TARGETS.get((identity.get("platform"), identity.get("architecture"))):
        raise ValueError("CLI compiled target differs from package platform/architecture")
    if build.get("profile") != "release" or not isinstance(build.get("host"), str) or not re.fullmatch(r"[A-Za-z0-9_.-]+", build["host"]):
        raise ValueError("CLI compiled build configuration is invalid")
    if not HEX.fullmatch(str(build.get("rustflags_sha256", ""))):
        raise ValueError("CLI compiled toolchain identity is invalid")
    verify_compiler_policy(build, root, expected)
    if not isinstance(build.get("features"), list) or any(not isinstance(v, str) or not re.fullmatch(r"[A-Z0-9_]+", v) for v in build["features"]) or build["features"] != sorted(set(build["features"])):
        raise ValueError("CLI compiled feature identity is invalid")
    if record["schema_version"] == 2:
        verify_compiler_inputs(identity.get("compiler_inputs"), binary, record)
    if "compiled_build" in identity and identity["compiled_build"] != record:
        raise ValueError("Saved compiled source record differs from CLI bytes")
    return record


def dep_info_paths(data):
    """Read prerequisites in rustc/Cargo Makefile dep-info, without execution."""
    text = data.decode('utf-8').replace('\\\r\n', '').replace('\\\n', '')
    for line in text.splitlines():
        if not line or line.startswith('#') or ': ' not in line:
            continue
        _, prerequisites = line.split(': ', 1)
        if not prerequisites.strip():
            continue
        words, word, index = [], [], 0
        while index < len(prerequisites):
            char = prerequisites[index]
            if char == '\\' and index + 1 < len(prerequisites) and prerequisites[index + 1] in ' \t#$\\':
                index += 1
                word.append(prerequisites[index])
            elif char.isspace():
                if word:
                    words.append(''.join(word)); word = []
            elif char == '$' and index + 1 < len(prerequisites) and prerequisites[index + 1] == '$':
                word.append('$'); index += 1
            else:
                word.append(char)
            index += 1
        if word:
            words.append(''.join(word))
        return words
    raise ValueError('Compiler dep-info contains no artifact prerequisites')


def compiler_inputs(binary, record, root, dep_info):
    """Bind fresh post-build compiler coverage to the binary and declared map.

    Producers supply the actual .d from the same completed build. This is a
    coverage check, not cryptographic proof against a malicious producer.
    """
    root = Path(root).resolve()
    raw = read_regular(dep_info, MAX_RECORD * 8)
    declared = record['product_source_files']
    inputs, generated, watches, declared_watches = {}, {}, 0, {}
    scheme = json.loads((root / 'product-source-inputs.json').read_bytes())
    watch_roles = {name: 'root' for name in scheme['roots']}
    watch_roles.update({name: 'optional' for name in scheme['optional_files']})
    for name in dep_info_paths(raw):
        path = Path(name)
        if not path.is_absolute():
            path = root / path
        # Root watches in older Cargo dep-info and source-origin watches are
        # metadata, not compiled source. They cannot add executable inputs.
        if path.is_relative_to(root / '.git'):
            watches += 1
            continue
        if path.is_relative_to(root):
            relative = path.relative_to(root).as_posix()
            if relative not in declared and relative in watch_roles:
                try:
                    metadata = path.lstat()
                except FileNotFoundError:
                    # Cargo also records a declared, absent optional/root watch.
                    # It is not a compiled file and has no fabricated file hash.
                    declared_watches[relative] = {'exists': False, 'kind': watch_roles[relative]}
                    continue
                if stat.S_ISLNK(metadata.st_mode) or getattr(metadata, 'st_file_attributes', 0) & 0x400:
                    raise ValueError('Compiler input watch must not follow a link or reparse point')
                if stat.S_ISDIR(metadata.st_mode):
                    declared_watches[relative] = {'exists': True, 'kind': 'directory'}
                    continue
            if path.is_dir():
                raise ValueError('Unexpected directory in compiler dependencies')
            if relative in declared:
                observed = hashlib.sha256(read_regular(path, MAX_RECORD * 64)).hexdigest()
                if observed != declared[relative]:
                    raise ValueError('Actual compiler input changed after compilation: ' + relative)
                inputs[relative] = observed
                continue
        if path.name in ('compiled-source.bin', 'compiled-source-range.rs') and path.parent.name == 'out' and path.parent.parent.name.startswith('decfit-'):
            data = read_regular(path, MAX_RECORD * 2)
            if path.name == 'compiled-source.bin' and extract(data) != record:
                raise ValueError('Generated compiler source frame differs from binary')
            generated[path.name] = hashlib.sha256(data).hexdigest()
            continue
        raise ValueError('Actual compiler dependency is outside the declared target inputs: ' + name)
    if not inputs or not any(name.endswith('.rs') for name in inputs):
        raise ValueError('Actual compiler source dependencies are missing')
    return dict(schema_version=1, scope='actual-compiler-inputs',
                binary_sha256=hashlib.sha256(binary).hexdigest(),
                compiled_record_sha256=digest(record), target=record['build']['target'],
                dep_info_sha256=hashlib.sha256(raw).hexdigest(),
                source_files=dict(sorted(inputs.items())), generated_files=dict(sorted(generated.items())),
                source_origin_watches=watches, declared_watches=dict(sorted(declared_watches.items())))


def verify_compiler_inputs(proof, binary, record):
    if (not isinstance(proof, dict) or type(proof.get('schema_version')) is not int or proof['schema_version'] != 1
            or proof.get('scope') != 'actual-compiler-inputs'
            or proof.get('binary_sha256') != hashlib.sha256(binary).hexdigest()
            or proof.get('compiled_record_sha256') != digest(record)
            or proof.get('target') != record['build']['target']
            or not HEX.fullmatch(str(proof.get('dep_info_sha256', '')))):
        raise ValueError('Post-build compiler coverage is missing or differs from the CLI')
    files = proof.get('source_files')
    generated = proof.get('generated_files')
    if (not isinstance(files, dict) or not files or not any(name.endswith('.rs') for name in files)
            or any(record['product_source_files'].get(name) != value for name, value in files.items())
            or not isinstance(generated, dict) or any(name not in ('compiled-source.bin', 'compiled-source-range.rs')
                or not isinstance(value, str) or not HEX.fullmatch(value) for name, value in generated.items())):
        raise ValueError('Post-build compiler inputs differ from declared target inputs')


def write_compiler_inputs(binary, dep_info, root, output=None):
    """Save the build's coverage beside a retained binary for package producers."""
    binary = Path(binary)
    data = read_regular(binary, 1024 * 1024 * 1024)
    proof = compiler_inputs(data, extract(data), root, dep_info)
    output = Path(output) if output is not None else Path(str(binary) + '.compiler-inputs.json')
    output.write_text(json.dumps(proof, sort_keys=True, indent=2) + '\n')
    return output
