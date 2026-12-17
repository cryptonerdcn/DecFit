# Fixed maintainer downloads

[All docs](../README.md) · [简体中文](maintainer-downloads_cn.md)

`scripts/fetch_hf_snapshot.py` fetches fixed assets for maintainers. The Rust installer uses its own download path. Product users do not need Python.

The snapshot command uses `scripts/maintainer_download.py`. Before creating output, it checks the complete saved metadata, repository ID, fixed revision, selected names, sizes and SHA-256 or Git blob identities. Paths must use simple ASCII components. Absolute paths, parent components, Windows drive and device names, case aliases, file/directory collisions, `.part` names and reserved local state names are rejected.

On POSIX, the scripts hold a directory descriptor for the selected output root. Directory traversal and file opens use relative descriptors and no-follow flags. The root and its descendants must belong to the current user and must not permit group or other users to write. Links, reparse attributes, multiply linked files and special files are rejected. Root ancestors must also be plain directories without links. The scripts do not change existing directory permissions.

Each download writes an exclusive, random, mode `0600` staging file. A chunk that would exceed the fixed size is rejected before writing. Content-Length and Content-Range must agree with the fixed size and requested offset. SHA-256 and Git blob checks read bounded blocks from the owned file descriptor. Activation creates the destination atomically and refuses an existing entry; it does not replace a concurrent file.

Existing valid assets are reused. A destination with a wrong size or hash is preserved and rejected. There is no `--force` option. A plain, single-link partial can resume: the script copies its bytes into a new staging file and requests the remaining range. A server `200` response restarts only the new staging file. On failure, an existing partial keeps its original bytes; the new suffix from that failed attempt is not saved over it. A failed new download can save a bounded partial through exclusive activation. Wrong-size or wrong-hash complete partials are preserved and rejected. Only the selected unchanged partial is removed after successful activation.

The snapshot script writes `verified-files.json` through the existing atomic report helper. A linked, unsafe, oversized or unrelated existing report is preserved and rejected.

The snapshot command runs on POSIX and refuses Windows. The product Windows downloader remains part of the Rust CLI.
