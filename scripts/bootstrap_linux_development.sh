#!/bin/sh
# Maintainer tooling only. Product installs never run this script.
set -eu
task_root=${1:?Usage: bootstrap_linux_development.sh absolute-development-directory}
case "$task_root" in /*) ;; *) exit 2 ;; esac
mkdir -p "$task_root/downloads" "$task_root/logs"
tool_root="$task_root/toolchains/rust-1.99.1"
archive="$task_root/downloads/rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz"
if [ ! -x "$tool_root/bin/cargo" ]; then
  curl -fL --retry 2 -o "$archive" https://static.rust-lang.org/dist/2026-10-15/rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz
  printf '%s  %s\n' 231fcae47ee950621374725b5fc3b5441d2fbda2955ac45dd7dc816d8876cfe7 "$archive" | sha256sum -c -
  mkdir -p "$task_root/toolchains"
  tar -xJf "$archive" -C "$task_root/toolchains"
  "$task_root/toolchains/rust-1.99.1-x86_64-unknown-linux-gnu/install.sh" --prefix="$tool_root" --without=rust-docs --components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu,rustfmt-preview --disable-ldconfig
fi
export PATH="$tool_root/bin:$PATH"
export CARGO_HOME="$task_root/cargo-home"
export CARGO_BUILD_JOBS=3
rustc --version
cargo --version
cd "$task_root/source"
cargo build --locked --release
