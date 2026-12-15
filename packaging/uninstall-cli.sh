#!/bin/sh
# Stop managed services with the CLI before removing the CLI store.
set -eu
prefix=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
exec "$prefix/install.sh" --prefix "$prefix" --uninstall
