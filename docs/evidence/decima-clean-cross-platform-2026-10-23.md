# Decima clean: native three-platform acceptance

[All docs](../README.md) · [简体中文](decima-clean-cross-platform-2026-10-23_cn.md)

Date: 2026-10-23. This record adds two local decision bindings: `decima-base-clean-int8-onnx-cpu` and `decima-base-clean-fp32-onnx-cpu`. They use Rust and fixed ONNX Runtime 1.30.0, with the CPU provider. No product Python environment or compiler is required. The [machine-readable evidence](decima-clean-cross-platform-2026-10-23.json) separates numeric-reference builds, final installed packages, earlier empty-cache checks and failure controls. Older evidence keeps its original build identity.

## Result and tested scope

| Platform | Actual host | New bindings | Current catalog: integrated / research |
|---|---|---|---:|
| macOS arm64 | macOS 27 / M4 Pro / 48 GiB | INT8 and FP32 CPU | 16 / 20 |
| Windows x86_64 | Windows 11 / i9-13900K / about 64 GiB | INT8 and FP32 CPU | 15 / 37 |
| Linux x86_64 | Ubuntu 24.04.3 / N100 / 15.37 GiB | INT8 and FP32 CPU | 7 / 33 |

These are binding counts, not independent family counts or hardware limits. Research candidates remain visible and cannot install. Existing Linux Laya/Decider numeric gates and unaccepted GPU routes remain in force. Three existing development hosts were tested. Other chips, clean systems, minimum OS versions and GPU backends do not inherit these results.

Each precision on each host passed **35 reference packets / 66 questions**, with zero difference in the compared public rounded answers. The reference uses the pinned upstream code, ONNX Runtime 1.30.0, Transformers 5.9.0, tokenizers 0.22.2 and NumPy 2.2.6. The reference has one CPU thread; the product reports four successful session threads. INT8 matches independent upstream `decide` calls. FP32 also matches the upstream multi-question batched mode in these cases. The original padded INT8 batching differs on 13 of 35 Mac control packets; independent question shapes are therefore retained. This does not prove raw tensor equality, all SDK modes or general model quality.

Complete packages were built and installed in dedicated user directories. Each precision on the full regression build (source05) passed real C/N/S API checks, the 60-context / 180-label suite, 30-sample short HTTP benchmarks, offline restart and current-build task selection. The final source06 packages change only TUI/README text. They separately passed a 10-context / 30-label current-build feedback check, 30-sample short benchmarks, offline, terminal and removal checks. Changing `DECFIT_CPU_THREADS` invalidated the old task evidence; restoring the environment restored its use. Mac and Linux also passed actual 80×24 terminal selection and Enter deployment; q retained the working API. Windows has native CLI acceptance and shared renderer snapshots; this record makes no final ConPTY claim.

The full regression build also checked Laya, Decider and MiniLM on Mac; Gutsy, Laya, Decider and MiniLM on Windows; and MiniLM on Linux. Linux Laya remains blocked by its existing numeric gate. These checks verify current CPU API and offline restart. They do not repeat every older route's independent numerical acceptance. Gutsy is restored accepted Windows work, not a new family from this survey. Model-specific input rules remain distinct: for example, Gutsy requires nonempty instructions, and Decider Noul needs instructions or true/false descriptions. Earlier controller assumptions that bare null must work everywhere were corrected without changing product code.

## Fixed assets and behavior

The model revision is `a37e006fd4015c3c96176c341f3d6620f8a101f3`; upstream code is `9705517ea8b0ca6612571187b40bab154e6d2583`. Seven selected model assets total **371,303,226 bytes INT8** or **1,319,536,449 bytes FP32**, excluding runtime downloads. Both have fixed size/SHA-256 and retained Apache-2.0 notices. The clean-training-data description is the publisher's disclosure, not an independent training audit. See the [INT8 manifest](../../assets/models/decima-base-clean-int8.json), [FP32 manifest](../../assets/models/decima-base-clean-fp32.json).

The supported subset is Choice, Noul and ordinal Score. Limits are 32 questions, 255 choice options, 10 score levels, 512 question-plus-state tokens, 64 option tokens and 16,384 encoded request tokens. Over-limit inputs return 422. The only question fitting follows the upstream duplicate-question rule at word boundaries; state and options are not silently cropped. Unsupported extensions such as `long`, `ordinal` and `over` are rejected. The CPU adapter keeps independent original graph shapes. Its bounded option cache checks complete token identity; state reuse requires the latest complete encoding, not a partial bidirectional prefix.

The final default uses up to four CPU threads, bounded by available parallelism. On N100, the 255-option control returned 200 in 15.60 seconds INT8 and 25.13 seconds FP32 on the numeric-reference build. A separate valid long request reached the 30-second limit, returned structured `request_timeout` / 503, and the following small C/N/S request passed with healthy status. The earlier one-thread failure that permanently degraded the service remains a failure control. Timings describe those exact inputs and builds, not general speed.

## Lifecycle and package identity

Earlier checks used actual empty model/runtime caches. Final package replay seeded previously downloaded fixed bytes and reverified them; it is not another empty-download claim. Compiler/Python/pip/uv execution was denied or excluded from the product environment. Linux also excluded `df`; disk checks now use the native OS call. Offline restart, shared-runtime preservation, running-model removal, removal of the final shared ORT user, unrelated-file preservation and repeated uninstall passed. Accepted source caches were retained separately. All goal-owned services were stopped.

The final source06 inventory SHA-256 is `47d01368be3d4bb6eb24cb56d7fa751e61da80e68d9f0afc3cf5e147fdc6c3ca`. Its frozen archive SHA-256 is `bf5083b348756502d0941f16a942fed6ca75fa35e41e6248ebc864302bfabfb2`. The source05 full regression build retains its separate identity. From the numeric-reference build to source05, only task-cache environment validation, conservative research-device metadata and Linux package README text changed. From source05 to source06, only TUI/README text changed, including removal of an obsolete Linux-mock notice. The adapter, model/runtime manifests, tokenizer, API math and graph code are identical. Final packages received their own functional and task-evidence checks; numeric results retain the earlier binaries' hashes.

| Local complete package | Archive SHA-256 |
|---|---|
| macOS arm64 | `6d0494e3b8ade2d50cd859bd54768fa1b90e6083d177666595ba8ca3762a57b2` |
| Windows x86_64 | `fa518fb99d295ce01e60dee57d145ff717835e62d1460243ceb344561bdf02c3` |
| Linux x86_64 | `3490d7c096f0422170dd3765709b99b66293dc635141eca69ae33c2064b0664d` |

These are unsigned local development candidates with exact working-tree inventories. Their base Git commit is not the complete build source. The formal clean-source release gate correctly refuses a dirty source snapshot. Public signing, notarization, clean-host acceptance and public download/Homebrew entry checks remain separate and incomplete. Package hashes establish integrity, not publisher authentication.

The authored regression has 20 contexts each in English, Chinese and Japanese. It exposes accuracy/Brier/Score-error tradeoffs and keeps both precisions on the Pareto shortlist. It is not held-out representative quality or calibration evidence. Exclusive peak memory, general quality, calibration and other-host latency remain `unknown`.
