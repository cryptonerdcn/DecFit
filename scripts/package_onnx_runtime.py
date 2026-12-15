#!/usr/bin/env python3
"""Stage the fixed ONNX Runtime beside a precompiled CLI."""
import argparse
from pathlib import Path

from release_common import copy_onnx_profile, verified_onnx_profile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("platform", choices=("macos", "linux", "windows"))
    parser.add_argument("cli_directory", type=Path)
    args = parser.parse_args()
    with verified_onnx_profile(args.package, args.platform) as profile:
        copy_onnx_profile(args.cli_directory, profile)


if __name__ == "__main__":
    main()
