# Mac release and maintenance

[All docs](../README.md) · [简体中文](mac-release-runbook_cn.md)

## 1. Build and Complete Package

The CLI embeds its compiled product-source map and build configuration. Packaging and strict verification reject an earlier same-version binary, a foreign target or a different source origin. Build again after any product input changes. Audit policy changes remain part of the full package source inventory. See [compiled source identity](build-provenance.md) for the input boundary and self-report limits.

```sh
MACOSX_DEPLOYMENT_TARGET=14.0 \
RUSTFLAGS="--remap-path-prefix=$PWD=DecFit --remap-path-prefix=$HOME=MaintainerHome" \
  cargo +1.99.1 build --locked --release --offline --bin decfit \
  --config profile.release.build-override.strip=false
python3 scripts/package_mac_test.py --output target/mac-release-candidate \
  --onnx-runtime-package /path/to/microsoft.ml.onnxruntime.1.32.0.nupkg
```

The package carries `share/decfit/runtimes/llama.cpp/manifest.json`, copied byte for byte from the trusted source manifest for its architecture. Selection downloads the published fixed b12020 precompiled archive and verifies its size, hash, complete file inventory and ABI before activation. Models have separate fixed identities. Users do not install a compiler, Python, pip or uv for these native routes. There is no source build fallback.

The old 0.3.35 wheel payload and its build and acceptance entries are retired. A new runtime requires a new source manifest, CLI and real inference checks. Old package and host reports retain their historical meaning; they cannot satisfy the current package contract.

### Fixed maintainer tools and the earlier Rust 1.88 workaround

Maintainer release builds use Rust/Cargo 1.99.1. The fixed compiler policy and official package hashes are in [toolchain inputs](../../assets/security/rust-toolchain.json). `Cargo.toml` keeps Rust 1.88 as the minimum source-compatibility requirement; this does not claim that new checks ran on Rust 1.88 on every platform. Users still receive precompiled packages.

The earlier arm64 build used Rust/Cargo 1.88.0 and a macOS 14.0 deployment target. On this macOS 27 host, the release build with inherited stripping produced a compiler macro library that `dyld` rejected with `mis-aligned LINKEDIT string pool`. The command above retains that local build-dependency override, including for compiler macro libraries. This historical failure does not prove that 1.99.1 requires the workaround. The final CLI keeps the release profile's `strip = true` setting. A build of the actual `zerofrom` consumer passed with this local override.

Keep the exact source, toolchain, deployment target, path mapping, override, build log and final CLI hash in the build record. Verify that the built CLI starts, then run complete-package and real inference acceptance. This host result does not establish a general minimum macOS version. Users receive precompiled packages; these are maintainer build commands.

## 2. Direct installation entrance

First run `shasum -a 256` on the archive, compare it with the manifest provided by the maintainer through trusted channels, and then unpack it. Run within the package:

```sh
./install.sh --prefix /absolute/dedicated/decfit
/absolute/dedicated/decfit/bin/decfit
```

Add `--replace` to update the same owned store. The installer verifies the full file inventory and SHA-256 values, retains each immutable CLI generation, and changes the launcher activation only after validation. It does not change PATH or read model caches. A running service started from a retained generation keeps the same executable path during a later update or rollback.

```sh
./install.sh --prefix /absolute/dedicated/decfit --replace
/absolute/dedicated/decfit/install.sh --prefix /absolute/dedicated/decfit --status
/absolute/dedicated/decfit/install.sh --prefix /absolute/dedicated/decfit --rollback
```

Install the current package in a new prefix if the desired path contains an earlier development installation. Keep existing development data in its original location.

Keep model caches outside the dedicated CLI store. The default cache layout meets this condition. `uninstall-cli.sh` removes only the owned CLI store and retained CLI generations. Use `decfit --model <id> uninstall` to remove a model. Exiting the TUI keeps a ready service. Stop services before CLI removal.

Use the installed CLI for the normal product flow. Record a full download separately from a run with prepared assets. [First use](../guides/getting-started.md)

## 3. local Homebrew bottle

```sh
python3 scripts/prepare_mac_homebrew.py \
  --archive target/mac-release-candidate/decfit-0.1.0-macos-arm64.tar.gz \
  --output target/mac-release-candidate/homebrew/decfit-p3.rb
```

The generated `decfit-p3` formula uses the local complete precompiled archive. Fixed runtime metadata and the CLI use the adjacent `libexec/bin` and `libexec/share` layout. The earlier local bottle result covers that package and macOS 27 arm64.

## 4. Signature, notarization and public issuance

Use this workflow when the chosen Mac entry requires Developer ID signing and notarization. Determine that requirement from the entry rules and acceptance results. [Distribution trust checks](../reference/security.md#publisher-authentication)

Prepare a signed stage first. The helper copies the complete package into a new private output directory, signs the CLI with **Developer ID Application** and Hardened Runtime, preserves the source-copied runtime metadata, and updates the per-file hashes. It saves the signed package in `decfit/` and its exact checksum identity in `signing.json`.

Before signing, the private snapshot must pass the same formal content checks as a release archive: current version and Mac architecture, a typed clean source identity, a matching CLI/build identity, complete checksums, source-bound security inventory, required licenses, trusted native runtime manifest and archive pins, and absence of private build paths. All directory inputs and any nested archive inputs share a limit of 100,000 members and 512 MiB of expanded data. The helper reserves outer sizes before it buffers payloads. A small checksum-complete directory is insufficient.

```sh
python3 scripts/sign_notarize_mac.py \
  --package /absolute/complete-package --output /absolute/private/signed-stage \
  --identity 'Developer ID Application: YOUR IDENTITY'
```

Keep the saved preparation directory unchanged. Record the CLI and package identity for any actual entry result. Direct installation and Homebrew results have their own records. [First-release testing](first-release-testing.md)

Health and inference use the selected loopback HTTPS service. The existing local client obtains the cache certificate and session credential through the same CLI, cache and port, verifies TLS, ignores proxy settings and rejects redirects or a different API-example origin. A 401 after the deliberate restart permits one session refresh. It does not use plaintext HTTP or disable certificate verification.

Use the same signing identity and an existing keychain profile to finalize the DMG. Keep passwords in the keychain.

```sh
python3 scripts/sign_notarize_mac.py \
  --prepared /absolute/private/signed-stage --output /absolute/private/notarized-stage \
  --identity 'Developer ID Application: YOUR IDENTITY' \
  --notary-profile EXISTING_KEYCHAIN_PROFILE
```

Finalization copies the saved complete package to private output. It compares the CLI, fixed runtime manifest, fixed archive and `SHA256SUMS` with `signing.json`. It verifies the existing CLI signature, checks the package before and after DMG creation, then signs and verifies the DMG. After an `Accepted` notary result, it staples and validates the DMG. Prepare a new signing directory if you have a version 1 record.

The native library bytes are fixed by SHA-256. CLI dynamic library loading requires the explicit library-validation entitlement. Apple Development certificates cannot replace public distribution identities. Gatekeeper, the actual download entrance, and all model routes to be released still need acceptance. The helper keeps `public_release_ready=false`; a prepared stage or notarized DMG does not prove public release readiness. Actual Apple signing and notarization need separate evidence.

Check the published files on a clean host with no development tools. Only document installation commands for verified distribution channels.

Source: [Homebrew bottle document](https://docs.brew.sh/Bottles), [Homebrew installation document](https://docs.brew.sh/Installation), [Apple Developer ID](https://developer.apple.com/developer-id/), [Apple notarized document](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution). The actual measurement of this project and these upstream process descriptions are recorded separately.
