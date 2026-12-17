# Compiled source identity

[All docs](../README.md) · [简体中文](build-provenance_cn.md)

Release tools reject a CLI with stale execution inputs. A binary hash identifies executable bytes. It does not establish which source produced them. Build identity detects ordinary mistakes; it does not authenticate a malicious builder or compiler.

## Three scopes

- **Target build:** The CLI records the complete bytes of the declared product inputs for its target, the actual Rust/Cargo versions and commits, features, flags digest and historical build origin.
- **Package payload:** `SHA256SUMS` or the Windows package manifest identifies the actual distributed files, including required licenses. Changed package bytes require new package hashes and signatures.
- **Maintainer snapshot:** `source_files`, source commit, dirty state and any verified export receipt describe the source context used to prepare that package. They include maintenance tools and other platform inputs. They are not all executable dependencies of every target.

These scopes are related but have different invalidation rules. An unrelated fixture change does not require another review of an unchanged scanner build or another CLI build with the same target bytes. Package producers still record the current snapshot and its actual dirty state.

## Current target contract

New builds use `decfit-target-source-v2`. `product-source-inputs.json` declares a conservative set for each target. Known, separately gated source modules for other operating systems and package-only license files leave the target map. Cross-platform metadata still included by the source stays in the map. Each source file is hashed in full, including inline tests and inactive `cfg` text. The collector does not remove source text or pretend that a declared set is the compiler's actual dependency graph.

The build script writes this declaration before compilation. After compilation, the producer reads the **actual dep-info from that completed build**, checks every source dependency against the declared map and checks generated identity data. It binds this coverage record to the CLI hash, compiled record, target and dep-info hash. The producer records it in `build-identity.json` as `compiler_inputs`. A dependency outside the declaration requires correcting the declaration and rebuilding. Old dep-info is not evidence for a new build. Rust documents dep-info as a Makefile input list in the [compiler reference](https://doc.rust-lang.org/rustc/command-line-arguments.html#--emit-specifies-the-types-of-output-files-to-generate).

Normal producers use the original binary's adjacent `.d` automatically. When retaining a binary outside the build directory, `compiled_source.write_compiler_inputs` saves `<binary>.compiler-inputs.json` from that build. Producers can read that bound sidecar automatically. Users do not copy dependency files or install build tools.

The v2 compiled origin remains the origin of the actual historical build. The package snapshot can have a later commit or export receipt when its target inputs are equal. The producer does not relabel the old binary as built at that later commit. The two origins remain visible separately. New target source, embedded assets, version, revocations, compiler policy, features or compiler flags require the corresponding new build record. A changed excluded fixture alone does not.

The passive verifier reads a bounded frame without running the candidate CLI. It checks source byte equality, version, target, recorded compiler policy, source-origin shape and the binary-bound compiler coverage. Signing, actual inference, numeric/device acceptance and clean-host deployment are separate evidence.

## Historical contract

Existing `decfit-product-source-v1` frames retain their conservative cross-platform map and exact compiled/package origin equality. The shared verifier accepts that historical contract without rewriting old receipts. New target-scoped records cannot be mixed with v1 records or with another binary's coverage.

`source_dirty` describes the package preparation tree. Neither contract proves that the historical compiler workspace or build environment was clean. A verified export validates its current frozen source inventory; its base commit is not a claim that the export was a clean checkout.

## Advisory evidence scope

A complete tree digest remains a traceable snapshot, not the default validity condition for every applicability decision. The existing Go OpenPGP decision uses `fixed-scanner-build-v1`: fixed scanner source, toolchain, tags and flags, locks, package graphs and binary identities, plus the actual builder/caller files and current advisory record. Unrelated product fixtures do not invalidate it. Changing any bound input or advisory does. No new exception is granted by this scope change.

A product reachability decision can use `product-subsystem-v1` with conservative source roots and build inputs. New callers under those roots invalidate it. Its scope must cover actual callers and features; one unchanged guard file alone is insufficient. Existing whole-tree-bound decisions keep their original semantics.

Maintainers build precompiled CLIs and runtimes. Users do not install Rust or other development tools, and no source-build fallback is added. See the [runtime distribution policy](runtime-distribution-policy.md).
