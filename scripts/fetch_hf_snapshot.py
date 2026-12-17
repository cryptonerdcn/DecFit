#!/usr/bin/env python3
"""Download selected fixed Hub files; see docs/maintainers/maintainer-downloads.md."""
import argparse
from pathlib import Path
from maintainer_download import fetch_fixed
from regular_input import read_regular, MAX_IDENTITY_BYTES


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--metadata", type=Path, required=True)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--files", nargs="+", required=True)
    args = parser.parse_args()
    def verified(repo, record):
        print(f"Verified {repo}/{record['name']}: {record['size']} bytes", flush=True)
    fetch_fixed(read_regular(args.metadata, MAX_IDENTITY_BYTES), args.root, args.files, on_verified=verified)


if __name__ == "__main__":
    main()
