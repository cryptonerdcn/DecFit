"""Collect component and asset identities for package provenance."""
import hashlib
import json
import re
import tomllib

from native_inventory import components as native_components


def inventory(root):
    rows = {}

    def add(ecosystem, name, version, source, **extra):
        key = (ecosystem, name, version)
        entry = rows.setdefault(key, dict(ecosystem=ecosystem, name=name,
                                         version=version, sources=[], **extra))
        if source not in entry["sources"]:
            entry["sources"].append(source)

    cargo = root / "Cargo.lock"
    for package in tomllib.loads(cargo.read_text())["package"]:
        if not package.get("source"):
            continue
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError("Unsupported Cargo dependency source; extend the audit explicitly")
        if not re.fullmatch(r"[0-9a-f]{64}", package.get("checksum", "")):
            raise ValueError("Cargo dependency has no valid fixed checksum")
        add("crates.io", package["name"], package["version"], "Cargo.lock",
            checksum=package["checksum"])
    for lock in sorted((root / "assets").rglob("uv.lock")):
        for package in tomllib.loads(lock.read_text()).get("package", []):
            if "registry" in package.get("source", {}):
                add("PyPI", package["name"], package["version"], lock.relative_to(root).as_posix())
    for lock in sorted((root / "assets/development").glob("*.lock")):
        for name, version in re.findall(r"^([A-Za-z0-9_.-]+)(?:\[[^\]]+\])?==([A-Za-z0-9_.+!-]+)", lock.read_text(), re.M):
            add("PyPI", re.sub(r"[-_.]+", "-", name).lower(), version, lock.relative_to(root).as_posix())
    for path in (root / "src/runtime/community.rs", root / "src/runtime/coreml.rs"):
        text = path.read_text()
        match = re.search(r'const UV_VERSION: &str = "([^"]+)"', text)
        if match:
            add("PyPI", "uv", match[1], path.relative_to(root).as_posix(),
                role="precompiled managed tool; PyPI identity used for advisory lookup")
    manifests = []
    for path in sorted((root / "assets").rglob("*.json")):
        value = json.loads(path.read_text())
        manifests.append({"path": path.relative_to(root).as_posix(),
                          "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                          "identity": {k: value[k] for k in (
                              "id", "package", "version", "revision", "commit", "source_commit",
                              "platform", "architecture", "build", "repo") if isinstance(value, dict) and k in value}})
    native, recursive = native_components(root)
    for item in native:
        # One source query can describe distinct fixed parent artifacts. Keep
        # each reviewed native node and its exact provenance bindings.
        key = (item["ecosystem"], item["name"], item["version"], item["native_id"])
        rows[key] = item
    return {"schema_version": 1, "scope": "Fixed Cargo, Python and native component inputs",
            "native_recursive_coverage": recursive,
            "components": sorted(rows.values(), key=lambda x: (x["ecosystem"], x["name"], x["version"], x.get("native_id", ""))),
            "asset_manifests": manifests}
