# One-step installation and runtime distribution policy

[All docs](../README.md) · [简体中文](runtime-distribution-policy_cn.md)

This is the authoritative development policy for installation, runtime distribution, and removal. The user confirmed it on 2026-09-30. It applies to DecFit and every binding, not only Decider. New user instructions take precedence. It implements [repository policy](repository-policy.md); the [TUI specification](../guides/tui-spec.md) defines interaction. Source-install designs in old research describe history, not formal-release defaults.

## 1. Formal release experience

Maintainers compile in their build environment. Users download verified programs, runtimes, and model assets.

- Ship a precompiled Rust CLI for each supported platform. Users do not install Rust or Cargo.
- After selection of a verified binding, automatically detect the environment, choose a runtime, download fixed versions, check integrity, deploy, start, verify the device, run real inference, and show local API access.
- The default flow does not require clang/GCC, CMake, Visual Studio, Python, pip, uv, manual builds, or dependency repair. DecFit manages required user-space runtimes.
- Do not depend on Ollaya binaries, daemon, registry, or API.
- If no suitable binary package exists, explain the platform/architecture/device limit. Never silently build from source or call a successful download runnable.
- Maintainer builds and explicitly selected advanced-user source builds are allowed. They are not an implicit fallback after user installation failure.

No compilation does not mean no system requirements. State and detect minimum OS, CPU instructions, system libraries, and GPU drivers. Do not install development tools or change drivers without user selection.

## 2. Separate models and runtimes

- Pin weights, tokenizer, and configuration revisions; check each SHA-256. GGUF is already a binary asset and need not be compiled into an executable.
- Build/select by OS × CPU architecture × ABI/minimum system × backend. Verify CPU, Metal, CUDA, and other routes separately.
- Executables with libraries and managed Python with precompiled wheels are both allowed. A single executable is not required; no manual environment setup is required.
- Record upstream source/version/commit, build configuration, platform/compatibility, every required URL/size/hash, licenses/attribution, real evidence, and the corresponding DecFit build.
- Do not inherit build-host-only instruction sets, such as treating `-march=native` output as general x86_64. Optimized packages need capability detection and verified scope.
- Activate only after integrity checks. Download, extraction, or inference failures keep reusable verified assets and identify the failed phase/retry entry. Offline mode never downloads or builds from source.

## 3. Platforms and third-party code

The [Mac](../platforms/mac-support-matrix.md), [Linux](../platforms/linux-support-matrix.md) and [Windows](../platforms/windows-support-matrix.md) matrices describe the target devices. Check each release on its native host. Historical host results cannot replace release acceptance.

DecFit manages the service and supplies adapters. Upstream authors retain the rights to their models and libraries. Ship the [notices](../../THIRD_PARTY_NOTICES.md) and applicable licenses with every package.

## 4. Homebrew and direct downloads

- Homebrew is a formal one-step entry with the same no-user-compilation acceptance. With working Homebrew on a supported host, one `brew install` installs the CLI. Model selection then triggers runtime/assets automatically. Do not download all models during CLI installation.
- Prefer formulae with platform bottles. A matching bottle installs precompiled output; project taps can supply bottles. Both a first project tap and later homebrew/core entry follow this policy. Entry into core is not a first-release prerequisite. See [Bottles](https://docs.brew.sh/Bottles).
- The matrix covers OS/architecture, prefix/Cellar compatibility, and binary dependencies. Missing bottles, incompatible prefixes, or an explicit source choice may invoke builds. Do not call those cases verified no-compilation entries or ignore them during acceptance. Declare source-only dependencies with `:build`. See [formula dependencies](https://docs.brew.sh/Formula-Cookbook#specifying-other-formulae-as-dependencies).
- A bottle installs the CLI. Model runtime preparation must also need no local compilation. CLI installation does not prove Decider runtime readiness.
- Do not assume clang is installed. Homebrew permits Apple Silicon bottle installation without development tools; source requirements are separate. See [installation requirements](https://docs.brew.sh/Installation).
- Formula build dependencies are for maintainers/source builds. Bottle and direct-download users must not install them for model deployment.
- Both entries share fixed assets, runtime selection, integrity, device/inference checks, and removal, but need separate entry acceptance.
- Save proof that a matching bottle was installed. Use that installed CLI for empty model/runtime caches, real API, and model removal. Cargo output cannot substitute.
- Public distribution first needs downloadable fixed runtime assets and manifests. Temporary local builds or cache hits cannot replace them.

## 5. Removal limits

- Stop the selected managed service/worker, then remove its model assets, private runtime, benchmark, and state. Repeated removal succeeds.
- Keep other models/services. Keep shared runtimes still in use and state the cleanup scope.
- Do not remove/change existing Homebrew, system Python, Xcode/CLT, GPU drivers, or shared system tools.
- Delete only managed paths with ownership/symlink checks. Never use global package removal to clean a model.

## 6. Formal one-step acceptance

For each advertised entry, test the actual download or package-manager path on a clean supported system. Record which publisher and platform-signing checks apply based on the entry and its results. [Distribution trust checks](../reference/security.md#publisher-authentication)

Each route advertised without development tools needs reproducible evidence:

1. Trace the fixed release assets, build configuration, licenses, manifests, and hashes. Verify bundled runtime files from a complete package. For runtimes obtained during deployment, verify a fresh download and its integrity.
2. Default installation from an empty DecFit cache on the target system with no compiler and no user Python/pip/uv installation. Record the environment/process and verify no source build/manual repair.
3. Load the specified model, verify its device, and pass real `choice`/`noul`/`score`, rejection, and regression API checks. A live port/process is insufficient.
4. Offline restart; understandable download/integrity/compatibility failures; reusable cache; no false success.
5. Removal, repeated removal, and reinstall; no selected-model managed process remains; other models/shared tools are intact.
6. Consistent CLI/TUI state, sources, and scope. Update [TUI specification](../guides/tui-spec.md) and Rust-rendered snapshots with interaction changes.

These tests prove installation/function, not general quality, calibration, other backends, or competitor superiority. Those need independent evidence. This policy alone does not change READY or tested scope.

## Runtime supplements and library profiles

In the 2026-11-02 baseline, Mac candidate `b886e4382285` passed offline Python 3.12.16 setup and Core ML CPU inference from a retained cache and an imported supplement. The Windows ZIP passed the native and then-current ONNX supplement checks and preserved a live service when the supplement was incomplete. Linux Kev and Von passed offline preparation, an actual task, restart, and selected-model removal from a fixed supplement. Each record applies to its tested package.

For a route that requires a runtime supplement, use the same model and platform on a connected host to prepare the supplement.

```text
decfit --model MODEL prepare-offline --output KIT_DIRECTORY
```

On the offline host with the original fixed model assets:

```text
decfit --cache-dir CACHE --model MODEL import-offline --input KIT_DIRECTORY
decfit --cache-dir CACHE --model MODEL --offline up
```

A supplement contains pinned original runtime/interpreter/source archives and, for managed Python routes, compatible wheels from the platform lock. It contains no credentials or installed environment. Model weights are separate. Import checks every required fixed input before copying raw cache assets; it does not stop a service or activate a runtime. Shared bindings can reuse a supplement when their required fixed runtime inputs are identical. Missing runtime or model inputs fail before the old service is stopped.

## Packaged ONNX Runtime

The complete macOS arm64, Windows x64, and Linux x64 packages include ONNX Runtime files under `runtimes/onnx` relative to the executable directory. Keep these files with the executable. DecFit checks the package files and system requirements before the model download. The service loads the native library through the Rust `ort` binding and verifies the API and build. Deployment then confirms the actual device and a real task response. ONNX models use the same runtime for normal deployment, offline restart, and local task comparison. Offline deployment requires the fixed model files in the cache. The package supplies the runtime. If the runtime files are missing or damaged, use a complete package.

Maintainers supply the fixed Microsoft CPU package to the package builder with `--onnx-runtime-package` on macOS and Linux or `-OnnxRuntimePackage` on Windows. The shared builder verifies the official archive and selects the native files, license, and notices for the target. The manifest records identities for release and runtime verification. [Microsoft C API packages](https://onnxruntime.ai/docs/get-started/with-c.html#builds) · [Fixed manifest](../../assets/onnx/runtime-manifest.json)

## Locked Python and llama.cpp

Ordinary Python preparation keeps `uv sync --locked --no-build`. A new offline environment with a wheel supplement uses the same bundled uv to export the fixed lock, create the private environment from the pinned interpreter, and install only hash-checked binary wheels without an index or network. Users install no Python, pip, uv or compiler.

New Mac shared-library installations extract the fixed library/alias/license profile from the unchanged official b12020 archive. All linked CPU, BLAS, Metal and RPC libraries remain where required by the archive. Existing complete caches remain accepted and are not automatically pruned. Runtime download size is unchanged. On arm64, the installed regular library/profile files decrease from 41,750,118 to 11,410,702 bytes; the new x86_64 regular-file total is 6,632,406 bytes. These figures exclude filesystem allocation and model weights, and do not describe total CLI, source-code or runtime-download size. They do not establish device or inference acceptance.
