#!/usr/bin/env python3
"""Check the exact included source map for maintainer package identity."""
import argparse
import json
from pathlib import Path

from release_common import collect_source_files, source_origin, source_identity


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-files", type=Path, help="Existing exact input map; otherwise collect the package source inputs")
    parser.add_argument("--binary", type=Path, help="Verify a prebuilt CLI's passive compiled-source record")
    parser.add_argument("--platform", choices=("macos", "linux", "windows"))
    parser.add_argument("--architecture", choices=("aarch64", "x86_64"))
    args = parser.parse_args()
    if args.binary:
        if args.source_files or not args.platform or not args.architecture:
            parser.error("--binary needs --platform and --architecture and cannot use --source-files")
        print(json.dumps(source_identity(args.binary, args.platform, args.architecture)))
        return
    if args.platform or args.architecture:
        parser.error("--platform and --architecture need --binary")
    files = json.loads(args.source_files.read_text(encoding="utf-8-sig")) if args.source_files else collect_source_files()
    result = source_origin(files)
    if args.source_files is None:
        result["source_files"] = files
    print(json.dumps(result))


if __name__ == "__main__":
    main()
