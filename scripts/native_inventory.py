"""Read direct fixed native inputs and fail if their source mapping is stale."""
import hashlib
import json
from pathlib import Path
import re
import tomllib


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("Native source metadata has duplicate JSON keys")
        result[key] = value
    return result


def metadata_json(path):
    return json.loads(path.read_text(), object_pairs_hook=unique_object)


def embedded_components(root, entries):
    """Require each known asset declaration to have one exact inventory owner.

    This checks ordinary inventory drift in reviewed source. It does not make a
    changed declaration trustworthy or authenticate a publisher.
    """
    owners = {}
    for entry in entries:
        identifier = entry.get("id")
        if not isinstance(identifier, str) or not identifier or identifier in owners:
            raise ValueError("Native input identity is missing or duplicated")
        owners[identifier] = entry
    declared = {}
    for path in sorted((root / "assets").rglob("*.json")):
        if path.is_symlink():
            raise ValueError("Embedded native metadata cannot follow a source link")
        metadata = metadata_json(path)
        if not isinstance(metadata, dict) or "embedded_components" not in metadata:
            continue
        bindings = metadata["embedded_components"]
        if not isinstance(bindings, list) or not bindings:
            raise ValueError("Embedded native declaration is empty or malformed")
        manifest = path.relative_to(root).as_posix()
        for binding in bindings:
            fields = {"id", "name", "version", "lookup", "parent_native_id", "provenance"}
            if (not isinstance(binding, dict) or set(binding) != fields
                    or any(not isinstance(binding[key], str) or not binding[key] for key in fields)):
                raise ValueError("Embedded native declaration is malformed")
            identifier = binding["id"]
            if identifier in declared:
                raise ValueError("Embedded native declaration is duplicated")
            child = owners.get(identifier)
            parent = owners.get(binding["parent_native_id"])
            parent_commits = [metadata[key] for key in ("source_revision", "source_commit", "commit")
                              if key in metadata]
            expected = {"component_id": binding["parent_native_id"], "manifest": manifest,
                        "provenance": binding["provenance"]}
            if (child is None or parent is None or child is parent
                    or any(child.get(key) != binding[key] for key in ("name", "version", "lookup"))
                    or child.get("embedded_in") != expected
                    or manifest not in parent["manifests"]
                    or not {manifest, binding["provenance"]}.issubset(child["manifests"])
                    or binding["provenance"] not in parent["manifests"]):
                raise ValueError("Embedded native input mapping is missing or stale: " + identifier)
            if parent["lookup"] == "osv_commit" and (not parent_commits
                    or any(value != parent["version"] for value in parent_commits)):
                raise ValueError("Embedded native parent source mapping is stale: " + identifier)
            declared[identifier] = expected
    for entry in entries:
        if "embedded_in" in entry and (entry["id"] not in declared
                                       or entry["embedded_in"] != declared[entry["id"]]):
            raise ValueError("Embedded native declaration is missing or stale: " + entry["id"])


def components(root):
    specification = root / "assets/security/native-inputs.json"
    data = metadata_json(specification)
    if data.get("schema_version") != 1:
        raise ValueError("Native input inventory schema differs")
    embedded_components(root, data["components"])
    result = []
    for entry in data["components"]:
        if entry.get("lookup") not in {"osv_commit", "vendor_mapping_unknown", "msrc_sug"}:
            raise ValueError("Native input has an unsupported advisory lookup")
        for check in entry["identity_checks"]:
            path = root / check["path"]
            if path.is_symlink():
                raise ValueError("Native input identity cannot follow a source link")
            if not path.is_file():
                raise ValueError("Native artifact manifest is unavailable: " + check["path"])
            if "field" in check:
                kind = check.get("format", "json")
                if kind not in {"json", "toml"}:
                    raise ValueError("Native identity check has an unsupported metadata format")
                try:
                    value = tomllib.loads(path.read_text()) if kind == "toml" else metadata_json(path)
                    for part in check["field"]:
                        value = value[part]
                except (KeyError, IndexError, TypeError, ValueError) as error:
                    raise ValueError("Native source identity field is missing or invalid: " + entry["id"]) from error
            else:
                match = re.search(check["pattern"], path.read_text())
                if not match:
                    raise ValueError("Native source identity field is missing")
                value = match[1]
            if value != check["equals"]:
                raise ValueError("Native source mapping is stale: " + entry["id"])
        commit = entry["lookup"] == "osv_commit"
        if commit and not re.fullmatch(r"[0-9a-f]{40}", entry["version"]):
            raise ValueError("Native source requires a complete fixed commit")
        artifacts = []
        for name in entry["manifests"]:
            path = root / name
            if path.is_symlink() or not path.is_file():
                raise ValueError("Native artifact manifest is unavailable")
            metadata = metadata_json(path)
            identities = {key: metadata[key] for key in ("version", "platform", "architecture", "archive", "wheel",
                          "archive_size", "archive_sha256", "size", "sha256", "source_sha256", "vendor_commit",
                          "commit", "source_commit", "source_revision", "targets") if key in metadata}
            artifacts.append({"path": name, "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                              "distribution": identities})
        if entry.get("compiled_asset_source"):
            path = root / entry["compiled_asset_source"]
            if path.is_symlink():
                raise ValueError("Compiled native asset source is a link")
            source = path.read_text()
            text = source.split("fn runtime_asset(", 1)[1]
            fixed = []
            manifests = entry.get("compiled_asset_manifests", [])
            if not isinstance(manifests, list) or any(name not in entry["manifests"] for name in manifests):
                raise ValueError("Compiled native manifest mapping is stale")
            for name in manifests:
                metadata = metadata_json(root / name)
                if metadata.get("version") != entry["release"] or metadata.get("source_commit") != entry["version"]:
                    raise ValueError("Compiled native manifest source mapping is stale")
                size, digest = metadata.get("archive_size"), metadata.get("archive_sha256")
                if (not isinstance(metadata.get("archive"), str) or not metadata["archive"]
                        or type(size) is not int or size <= 0
                        or not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest)):
                    raise ValueError("Compiled native archive identity is invalid")
                fixed.append({"archive": metadata["archive"], "size": size, "sha256": digest})
                if "dependency_archive" in metadata:
                    fixed.append({"archive": metadata["dependency_archive"],
                                  "size": metadata["dependency_archive_size"],
                                  "sha256": metadata["dependency_archive_sha256"]})
            # Only retained unintegrated targets still use literal fallback
            # metadata. Integrated archives above share the product manifests.
            fallback = []
            for block in re.findall(r"RuntimeAsset\s*\{(.*?)\n\s*\}", text, re.S):
                name = re.search(r'name:\s*"([^"]+)"', block)
                size = re.search(r'size:\s*([0-9_]+)', block)
                digest = re.search(r'sha256:\s*"([0-9a-f]{64})"', block)
                if name and size and digest:
                    fallback.append({"archive": name[1], "size": int(size[1].replace("_", "")), "sha256": digest[1]})
            if not fixed and not fallback:
                raise ValueError("Compiled native asset table could not be inventoried")
            fallback_release = re.search(r'const FALLBACK_VERSION: &str = "([^"]+)"', source)
            fallback_commit = re.search(r'const FALLBACK_COMMIT: &str = "([0-9a-f]{40})"', source)
            artifacts.append({"path": entry["compiled_asset_source"], "fixed_archives": fixed if manifests else fallback,
                              **({"asset_manifests": manifests,
                                  "retained_target_metadata": {"archives": fallback,
                                      "release": fallback_release[1] if fallback_release else None,
                                      "source_commit": fallback_commit[1] if fallback_commit else None},
                                  "fallback_scope": "retained unintegrated target metadata; not platform or inference acceptance"}
                                 if manifests else {})})
        result.append({"ecosystem": "GIT" if commit else "Native", "name": entry["name"],
                       "version": entry["version"], "sources": [specification.relative_to(root).as_posix()],
                       "native_id": entry["id"], "release": entry["release"], "roles": entry["roles"],
                       "lookup": entry["lookup"], "primary_sources": entry["primary"],
                       "artifact_manifests": artifacts, "coverage_reason": entry.get("reason"),
                       **({"embedded_in": entry["embedded_in"]} if "embedded_in" in entry else {}),
                       **({"source_review": entry["source_review"]} if "source_review" in entry else {})})
    return result, data["recursive_coverage"]
