#!/usr/bin/env python3
"""Write the package's pinned input inventory. Maintainer Python 3.11+ only."""
import argparse
import json
from pathlib import Path

from release_common import write_security_inventory


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--identity", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    identity = json.loads(args.identity.read_text(encoding="utf-8-sig"))
    print(write_security_inventory(args.output, identity))


if __name__ == "__main__":
    main()
