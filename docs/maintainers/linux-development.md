# Linux development and acceptance

[All docs](../README.md) · [简体中文](linux-development_cn.md)

The actual host, SSH account, work directories, toolchain environment, and artifact paths stay in the ignored local `docs/local/development.md`. Raw material in `docs/local/` is also excluded. Repository scripts accept directory arguments instead of personal host addresses or accounts.

## Maintainers

`scripts/bootstrap_linux_development.sh` is for maintainers. It pins the official Rust 1.99.1 archive and SHA-256, and keeps the toolchain/Cargo cache in the development directory. It changes no login, system tool, driver, or Docker state. The fixed source commits and platform package hashes are in [toolchain inputs](../../assets/security/rust-toolchain.json). Mac metadata and compiler checks do not establish new native Linux execution.

Run `cargo build --locked --release --bin decfit`. Record the toolchain, commit and source changes. Run native Linux inference on the target Linux system.

Package the built x86_64 ELF CLI with `scripts/package_linux.py`. Supply the compiled executable with `--bin`, a new package directory with `--output`, and the fixed NuGet archive with `--onnx-runtime-package`. The packager verifies the Microsoft NuGet archive and extracts the fixed Linux x64 files. It puts ONNX Runtime in `bin/runtimes/onnx` and includes licenses, runtime manifests, build identity and `SHA256SUMS`. Models and other runtimes download when needed. Record the binary and archive hashes for each source or package change. [Shared ONNX manifest](../../assets/onnx/runtime-manifest.json) · [Linux llama.cpp manifest](../../assets/linux/llama-cpu-manifest.json)

See the release runbook for the complete package installation entry. An offline run with existing assets records the source of those assets. Identify x86 and ARM INT8 graphs separately in cross-platform results. [Linux release runbook](linux-release-runbook.md)

## Users

Extract the complete precompiled package. Run `bin/decfit` and select a native CPU binding that passed its gates. CLI and TUI share deployment: automatic download, integrity checks, runtime setup, startup, real inference, then a loopback API. A missing required system ABI is explained before large weight downloads. Users do not compile or install Python. For Kev/Von CPU, the CLI supplies a private precompiled interpreter and wheels. Locks are in `assets/linux/kev` and `assets/linux/von`.

New DecFit-owned runtime directories and files use private permissions even under umask `0002`. Unix managed children set umask `0077` only in the child before execution, so uv-created files also meet private cleanup rules. The caller/system mask stays unchanged. Actual default-cache MiniLM and fresh Kev/Von first setup, offline inference/restart and selected/repeated removal passed. No model precision, numeric or resource threshold was reduced. Existing group-writable cache paths or ancestors are still refused. An earlier failed runtime cache with mode `0775` is not automatically changed with chmod. Use the normal default path or a new private cache under trusted ancestors, and keep the old cache for inspection or explicit selected recovery. Do not loosen this rule to reuse an unsafe custom parent.

Actual package paths come from `package-manifest.json`. Do not present unpublished download or Homebrew commands as working entry points. See [Linux scope](../platforms/linux-support-matrix.md).

Earlier CPU comparisons, thread measurements and deployment results keep their original host, model and input identities. [Linux support matrix](../platforms/linux-support-matrix.md)
