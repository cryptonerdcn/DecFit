# Security controls and limits

[All docs](../README.md) · [简体中文](security_cn.md)

See the [security reporting policy](../../SECURITY.md) for private reporting and support scope. This document describes controls in the current source. Platform execution and public release acceptance remain separate evidence.

Future changes follow the [security revision defaults](../maintainers/project-improvement-principles.md#security-revision-defaults). The controls described here are the current implementation, not a requirement to retain every past design choice.

## Local access and execution

DecFit keeps its main service on IPv4 loopback and uses HTTPS by default. The CLI creates a private cache-scoped certificate and key. Current clients verify the managed certificate and do not fall back to plaintext HTTP. No user OpenSSL installation, OS certificate-store change, or global TLS callback is required. Model/status endpoints require a session key. An owner credential stays in a private cache file and is never sent to the API. A small challenge endpoint proves server possession through HMAC bound to a fresh client nonce. The client derives a different session key for the random server instance. Restarting the server rejects previous sessions. Host and Origin checks also apply to the challenge. The challenge returns no model or health information. `api-example` and CLI checks perform this flow automatically; explicit `api-key` output is sensitive. See [local API access](local-api-security.md) for SDK setup and limits.

Generated requests use literal `127.0.0.1` and disable proxies and redirects. curl skips automatic user configuration files; PowerShell uses its own HTTP handler without changing system proxy settings. A custom client must keep the same destination and transport controls before it sends a session key.

Julia's separate native service uses an independent, unique private key file. After connecting, DecFit checks the exact server-side TCP endpoint against the owned native process, with process identity checks before and after that check. The request uses that connection without a reconnecting connector. If ownership cannot be confirmed, it sends no key or request body. Startup also checks the private listening-success log. Upstream minimal readiness endpoints remain public; inference and metadata require the key. Credentials are not included in model URLs or normal process arguments.

Default `--isolation managed` keeps fixed assets, revocation and ABI checks, private state, a filtered child environment, authenticated loopback HTTPS and owned lifecycle control. It does not apply an OS confinement profile. Laya, ONNX, Decima and Vela use their original adapters inside the owned API service; Python/Core ML workers and Julia's native server keep their required process topology. `--isolation require` explicitly adds enhanced OS isolation and never falls back to managed mode or another device. The recorded exact Mac host qualification and Linux/Windows policy gaps apply to enhanced mode, not default deployment. Each mode still needs real model/device acceptance. See [worker isolation](worker-isolation.md).

The API process, downloads, `uv` preparation, trusted launchers/brokers and their startup dependencies, OS services and drivers remain trusted. Environment filtering, bounded admission, adapter input contracts and bounded worker messages do not guarantee a fixed memory or latency limit for every model. Enhanced ABI/import probes and model workers use their selected OS boundary. Managed mode uses normal user runtime permissions; an unknown malicious official release can pass integrity checks. These controls do not isolate every third-party component in DecFit.

Managed child commands force the fixed ONNX Runtime constructor telemetry disable setting before native loading. The shared ONNX initializer rejects a missing or changed setting, keeps the C API disable call, and explicitly creates the native environment during its probe. This controls that runtime's application telemetry, preserves OS and sandbox security logging, and adds no worker permission. It does not prove that no telemetry upload occurred in an earlier run.

The Mac launcher fixes the native Metal device count from trusted access: CPU uses zero; admitted Metal uses one. Command environment values cannot override it. This avoids unnecessary GPU initialization for CPU startup while retaining the same OS policy and CPU model placement settings. The native probe now exercises backend startup and labels its CPU-only scope; model and Metal acceptance remain separate.

Saved Unix service control binds operations to the instance. Mac uses audit-token signaling and confirmed exit. Linux uses a live pidfd received over a private authenticated channel. Windows verifies process creation time. The CLI keeps unverified processes outside service control.

## Models and installed components

Model, tokenizer, configuration, runtime, interpreter and loader identities are separate. Downloads use reviewed versions, sizes and hashes. The product does not silently build a runtime on the user's machine. Safe paths, archive/link handling and managed removal limit filesystem effects.

Managed macOS llama.cpp files and links must match the fixed archive-derived inventory embedded in the CLI. New library installations select its complete library/backend/license profile; old complete caches remain accepted. Unknown extra files, changed hashes or unsafe links fail. A mutable receipt cannot approve different bytes. Python repair uses a new generation-owned interpreter whose complete file/link identities are checked before execution. Older paths stay until explicit selected-model removal. `repair --api-trust` rotates only the selected cache/port through a recoverable transaction and retains model/runtime assets; a valid identity repairs its derived certificate without rotation.

Hashes establish admitted byte identity. They do not establish benign upstream intent or that a binary matches its claimed source. Native model parsers can have memory errors or denial-of-service flaws. A tensor-only model can still contain triggered behavior or fail on adversarial input. Use real task tests and keep model output separate from permission to execute tools or grant access.

The compiled security policy rejects the specifically recorded unsafe runtime identities on the paths it covers. A new advisory still requires a reviewed CLI/policy/package update. An old CLI with an old offline cache does not learn new withdrawals automatically. Offline inference does not silently contact a security service. Keep the CLI and affected managed components current; do not restore a known-revoked runtime through an old binary or an unreviewed rollback.

## Private records

Managed credential, state, log and report writers use the private filesystem helpers. They reject unsafe links and use exclusive temporary writes. OS ownership and access checks remain platform-specific; each supported host needs its own acceptance.

Benchmark history can retain full requests. Evaluation reports can retain requests, expected answers and responses. Upstream logs can contain model/runtime details or input-dependent errors. Owner-only storage reduces accidental access; it does not make a report safe to publish. Share reviewed summaries, remove private text/images, credentials, personal paths and raw errors, and keep source/artifact hashes needed to assess the result. Model removal and CLI removal have different scopes; do not assume CLI removal deletes all raw history.

## Component identity

The runtime and model manifests describe the fixed supported inputs. Release packages include a source-bound component inventory. The inventory records component names, pinned inputs, and hashes. Review current upstream information when updating a dependency. Historical advisory and secret-check results apply to the versions and source recorded at the time.

## Publisher authentication

For the 0.1.0 archives, use the SHA-256 values from the trusted release notes. The one-command installer checks its script and archive against fixed hashes. These checks do not authenticate a publisher. This build has no publisher signature or Apple notarization.

For each proposed public entry, record how users obtain it from the expected source, which integrity and publisher checks apply, and which platform or channel rules govern signing. Test the exact downloaded files on a clean supported system with its protections enabled. Use the channel rules and the test results to decide which signing or authentication work is required before approval. For example, verify Apple signing and notarization for a Mac disk image that must pass Gatekeeper and Authenticode for a Windows entry whose policy requires it. A verified release attestation from GitHub immutable releases can establish the association between the release, source commit, and assets. Use the independent release key when that is the chosen verification method. [GitHub immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) · [Installation acceptance](../maintainers/first-release-testing.md)

Windows publisher mode verifies a signature over the complete manifest with an independently trusted RSA public-key fingerprint before copying and activating package code. The store keeps this policy for later resolve, update and rollback operations. Its launcher starts a trusted store manager, not a candidate-supplied manager. Signing only the EXE is insufficient. Local preview stores remain explicitly unauthenticated consistency checks and cannot downgrade an existing publisher-authenticated store.

The package source clean flag checks included source bytes against exact HEAD blobs; verified exports remain dirty. Strict package/signing checks read the CLI's embedded source record without executing it. Version 1 keeps its original conservative source contract. Version 2 compares the declared target inputs and checks actual compiler dep-info, or its binary-bound sidecar, while keeping the original compiled origin separate from the current package/maintenance snapshot. An unrelated fixture commit need not force recompilation of unchanged target bytes. Changed target inputs still reject an ordinary same-version stale executable. These records are build self-reports, not builder authentication. See [build provenance](../maintainers/build-provenance.md).

Packages contain a source-bound `security-inventory.json`. Maintainer Python 3.11 or newer writes a deterministic snapshot of fixed components. The build identity and external package manifest record its hash. The inventory also binds each recorded input and the source file map. Advisory results have separate records.

Both draft preparation and authenticated package verification require the current complete platform payload. The verifier uses its own reviewed source checkout for installer, notice, license and bundled-manifest identities; the package source map must contain the same hashes. macOS requires the exact source-copied native runtime manifest and its fixed official archive identity; the retired Decider wheel is not a current payload. Linux requires both packaged runtime manifests. Windows requires the exact pinned VC manifest and all seven fixed CRT files in both the CLI directory and `runtime-windows/`. POSIX CLI and installer files must have owner execute permission; POSIX members must not have setuid or setgid bits. A candidate cannot approve replacement runtime bytes by changing its own manifest and checksums. Run the verifier from a trusted checkout with the reviewed inputs for the candidate; a different input identity requires review. These checks do not execute candidate code or prove platform compatibility or inference.

Draft preparation and publisher authentication use the same complete-package check. Without `--require-authenticity`, the draft records `not_checked` for the independent-key check. Approval depends on the evidence for the selected distribution entry.

Package, build and inventory records use schema `1`, a nonzero 40-character source commit, and an explicit Boolean `source_dirty`. A local draft can record dirty source. Publisher authentication and Mac signing require clean source. Mac signing preparation uses schema `2` and verifies its private snapshot with the complete-package verifier before signing. Finalization checks the saved CLI, prepared checksums, fixed runtime manifest and archive before it creates and notarizes the DMG.

Strict Windows preparation also checks the inner file manifest before installer handoff. Its schema, current version, Windows/x86_64 fields and candidate type must match the builder contract and outer/build identities. File sizes must be nonnegative integers, and hashes must be lowercase SHA-256 strings. Paths and file sets must match the package. Duplicate JSON names and case aliases are rejected, including nested file-record fields. The inner manifest must fit the native installer's 1 MiB read limit. The current inner schema has no required source fields; source identity remains bound through the outer manifest, build identity and security inventory.

The optional Windows `package-manifest.sig` must contain 1 to 16,384 bytes and match its outer recorded hash. This is the only candidate trust sidecar used by the current builder/installer. No public key is discovered from a candidate filename. The independent `TrustedPublisherKey` input has a separate 65,536-byte native limit. Accepting bounded sidecar bytes and a matching hash does not verify their publisher signature.

Use the existing release tool when the selected entry verifies an independent signature on the complete package manifest.

```sh
python3 scripts/prepare_first_release.py --require-authenticity \
  --package-manifest <candidate/package-manifest.json> --signature <manifest.sig> \
  --trusted-public-key <independent-publisher-public.pem> \
  --trusted-key-sha256 <independently-confirmed-key-sha256> \
  --expected-source <exact-clean-source-commit> --output <local-draft.json>
```

Repeat the manifest/signature arguments in matching order for additional platforms. The key/fingerprint must come from an independently authenticated channel, not only the candidate directory. `scripts/verify_release.py` applies the same package authentication to one candidate. Maintainer OpenSSL comes from the system path on POSIX or an explicit trusted absolute `--openssl` path on Windows; a candidate-supplied verifier is rejected. Signed bytes and the matching archive are copied to private snapshots before parsing, so candidate-path changes cannot substitute other bytes during validation.

Record publisher verification, platform signing when required, clean-system and inference results, and approval to publish for each selected entry. The preparation script always writes `publication_ready=false` because its result is a local package check.
