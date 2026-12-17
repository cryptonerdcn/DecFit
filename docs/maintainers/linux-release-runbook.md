# Linux release and maintenance

[All docs](../README.md) · [简体中文](linux-release-runbook_cn.md)

Build the x86-64 CPU package on Linux. Check glibc, AVX2 and FMA before deployment. See [Linux support](../platforms/linux-support-matrix.md).

## Build and package identity

Build on the supported Linux x64 target with the fixed Rust/Cargo 1.99.1 toolchain. `rust-toolchain.toml` selects the version. The toolchain record contains the official package hashes and source commits. [Toolchain inputs](../../assets/security/rust-toolchain.json)

```sh
cargo build --locked --release --bin decfit
python3 scripts/package_linux.py \
  --bin target/release/decfit --output target/linux-release-candidate \
  --onnx-runtime-package /path/to/microsoft.ml.onnxruntime.1.32.0.nupkg
```

The complete package supplies ORT under `bin/runtimes/onnx`.

The package contains `bin/decfit`, license, third-party notices, fixed runtime manifest, `build-identity.json` and file-by-file `SHA256SUMS`. External `package-manifest.json` records the archive size, archive SHA, CLI SHA, and identity file SHA; the identity file also records the hashes of all src/assets and Cargo manifests. The baseline commit of a development package cannot replace the identity of uncommitted source files.

The CLI requires glibc 2.39. The pinned ORT 1.32.0 library requires glibc 2.28 and GLIBCXX_3.4.22. The pinned llama.cpp b12020 library requires glibc 2.34, GLIBCXX_3.4.30 and libgomp.so.1. The CLI checks the CPU instruction and system ABI requirements for the selected runtime. Missing requirements produce a deployment error.

## Run the package

Check the archive SHA-256 before extraction. Extract the complete archive to a private directory. Run these commands from its parent directory.

```sh
cd decfit-0.1.0-linux-x86_64
sha256sum -c SHA256SUMS
./bin/decfit
```

TUI Select the READY entry and press Enter on the Deployment page. The CLI automatically downloads the fixed model and necessary runtime, verifies, starts and checks the real inference. Kev/Von uses the private precompiled Python/uv/CPU wheel automatically provided by DecFit; users do not need to prepare Python, pip or uv. Lockdown installation uses `--locked --no-build`.

On the N100, Von caused paging. Select it manually if the host has enough memory.

CLI example:

```sh
./bin/decfit --model kev-0.8b-torch-fp32-cpu --device cpu up
./bin/decfit api-example --json
./bin/decfit status
./bin/decfit stop
./bin/decfit --model kev-0.8b-torch-fp32-cpu uninstall
```

default cache is located in the user directory; `--cache-dir` can choose a dedicated absolute path. By default, the service listens to `127.0.0.1:11436` of the running machine. After starting on the remote Linux, the Mac can be accessed through the SSH forwarding actively established by the user, and the localhost of the Mac cannot be regarded as the localhost of Linux. Cross-SSH time is reported separately from Linux native time.

Complete candidate package provides user directory installer. After decompression execute:

```sh
./install.sh --prefix "$HOME/.local/decfit"
"$HOME/.local/decfit/bin/decfit" doctor --json
```

runs the `install.sh --prefix /absolute/dedicated/prefix --replace` update from the new full package. The installer first checks all files, retains the old generation, and then switches the entry atomically. Use `install.sh --prefix /absolute/dedicated/prefix --rollback` in the installation directory to restore the previous version; `--status` to check the current version. Failed updates, corrupted older versions, concurrent installations, links and foreign directories will not change the current activation status. There are actual checks for Unicode and whitespace paths.

First use `decfit stop` to stop services that are no longer needed, and then run `uninstall-cli.sh` in the installation directory. Only the exclusive CLI store is removed and the external model cache is retained. Model unloading still uses `decfit --model MODEL uninstall`. Do not put user files into the CLI store; the installer refuses to delete them altogether when it finds foreign root files.
The startup entry uses shell built-in operations, and the complete reserved generation can also be found under the minimalist PATH. Model execution does not depend on the user's Python or compiler. The normal Linux shell/coreutils is still used for installation and manifest verification. This user directory installer does not provide system-level services or apt/rpm registration.
