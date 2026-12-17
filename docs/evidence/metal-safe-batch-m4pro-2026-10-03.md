# Decider Metal and Kev automatic batch correction

[All docs](../README.md) · [简体中文](metal-safe-batch-m4pro-2026-10-03_cn.md)

Historical test on October 3, 2026. The host was an Apple M4 Pro with macOS 27 and 48 GiB of memory.

## Results and scope of support

Safe batching of Kev 0.8B and 4B has been implemented. Rust accepts up to 8 requests within a collection window of up to 2 ms; each request preserves the original problem split, padding, and computation graph shape. Adjacent requests with the same complete encoding state share a prefix; only requests with the same complete model encoding are combined within the batch. Answer IDs, tags, usage, and response attributions are still generated separately.

Decider Metal continues to keep up the research. Increasing KV accuracy, specifying matrix accuracy, turning off fusion, modifying the Metal F32 matrix kernel, and attempting hybrid CPU/GPU execution did not restore the original CPU output accuracy. The experimental libraries did not make it into the distribution package; the three Decider GGUF product paths continue to use the fixed precompiled CPU libraries.

Linux/Windows is still mock. 14 is not verified for other Mac chips or macOS; 14.0 is only a build target for existing runtimes. Numerical inspection of the batch only demonstrates consistency with the established MLX BF16 path, does not change previous MLX differences with the standalone Torch FP32 control, and does not demonstrate general quality or probabilistic calibration.

## Fix calculation boundaries for batch processing

The original plan combined multiple requested questions into a larger matrix. The BF16 kernel changes with the matrix shape, causing probability and score differences to exceed limits. The new scheme uses independent request graphs: each graph follows the fixed Kev upstream `rows_of`, `rows_per_pass` and padding, respectively copies the KV, convolution and loop state, and then submits them to MLX together. The total number of prefix copies and question lines submitted per submission does not exceed 16,384 tokens.

Same-batch deduplication uses the complete `model.encode` results, including all model inputs. Cannot reuse only by state length, number of questions, or answer ID. Different states are maintained in order and executed in groups; errors clean the prefix cache and prepare it again for the next valid request. There is no permanent result caching across requests.

The queue capacity is 32. Queuing requests must start within 1 seconds; if the queue is full or the queue times out, HTTP 503 will be returned, and expired tasks will no longer be executed. The total wait limit for worker transmission and inference is 180 seconds; the caller reserves 1 seconds to receive failure results. Response length, model, answer ID, type, value, and execution count are all checked. Health status degraded by protocol corruption or worker failure; request parameter error persists HTTP 422.

`data[0].batching` of `GET /v1/models` displays the mode, upper limit, and the number of requests that this service process has started processing, the number of batches, the maximum batch size, and the number of executions after deduplication. It's diagnostic data, not a throughput promise. The original HTTP request structure, CLI commands and TUI operations remain unchanged.

## Independent numerical verification

- 0.8B and 4B are 20 groups and 123 requests. Each group is directly called twice for comparison. The typed results are consistent with the value of a single request.
- The 18 group of each model has the same state input and the unrounded probability is compared, and the maximum difference is 0; the prefix content is unchanged.
- The input contains 2/4/8 duplicate requests, answer ID aliases, 1–16 different question shapes, same length but different content, 255 options, 3,001-token prefix close to the state upper limit, and multiple budget waves.
- Too long state and problem sandwiched between valid requests; error isolation, runtime failure cache clearing, and valid request recovery all pass.

The corresponding script is `scripts/validate_kev_safe_batch.py`, and the original results can be found in 0.8B and 4B. These are direct library tests; public API, service lifecycle, and installation acceptance are listed separately.

Fixed 0.8B chart scheduling timing in total 9 groups, 5 times in each mode, in alternating order; the results are calibrated each time. The time-consuming change of the independent graph relative to the serial graph is about 0–2%, and we do not claim general throughput improvement based on this. For details, see Graph Scheduling Original Timing. The benefit from merging duplicate entries in the same batch is measured using the public HTTP described below.

## Positioning results for Decider Metal

3 input/17 lines using same 0.8B Q8_0 file, fixed llama-cpp-python 0.3.35 library, fixed CPU reference. The CPU default path probability and logits difference are both 0. The maximum probability difference of the original Metal is 0.0133868754; after F32 KV, turning off flash attention and fusion, it is 0.0133783817, which is still beyond the limit.

The fixed source code reveals two different computational boundaries: CPU's Q8 matrix dot product quantizes activation; Metal uses another multiplication path. Metal's F32×F32 matrix kernel also converts input to half, and that version of the pipeline chooses not to read `ggml_mul_mat_set_prec`. Merely setting this parameter does not change the Metal core selection.

To isolate storage quantization, study F32 GGUFs were generated tensor-by-tensor with fixed Q8 values, collating the values and shapes of all 320 tensors. It retains the dequantized weight value, but changes the calculation path of CPU activation and cannot replace the acceptance of the original Q8 checkpoint. The maximum probability difference between this F32 CPU and the original Q8 CPU is 0.0130120814.

| Research configuration| control| maximum probability difference|
|---|---|---:|
| F32 file, original Metal default kernel| The F32 CPU| 0.0005258024 |
| F32 file, F32 KV, turn off fusion| The F32 CPU| 0.0003663301 |
| F32 file, floating point matrix kernel patch, turn off fast math| The F32 CPU| 0.0002667308 |
| Original Q8 file, same Metal patch and precision settings| Original Q8 CPU| 0.0135838389 |
| The original Q8 file and 187 Q8 tensors are set to the CPU, and the rest are mixed and executed.| Original Q8 CPU| 0.0214344859 |

These 17 rows don't have argmax flipping, but that's not a substitute for probability and fractional consistency. The hybrid path produces 231 graph segments and does not gain numerical benefit, so it is not used. The floating-point kernel patch is only a diagnostic tool for the maintainer and does not accept other models, chips, or all operators; it cannot be used directly as a user runtime.

Research scripts: `scripts/diagnose_decider_metal.py`, `scripts/materialize_decider_f32.py`, `scripts/build_research_metal.py`; patch is `scripts/runtime-patches/research-metal-f32.patch`. The build only replaces the Metal plugins in the isolated directory, CPU and the rest of the libraries are preserved byte-for-byte. The original control experiment, conversion identity, patch construction parameters, loading output and failure records are saved in the directory with the same name.

Under the existing CPU consistency contract, the next Metal work needs to maintain quantized activation semantics and check loop states and reduction orders on a per-operator basis. If the product has an additional GPU numerical contract, independent GPU reference, labeling and calibration acceptance are required, and the cross-CPU differences are made clear to users; this contract is not used this time.

## Build and accept identities

The current test packet is `target/metal-safe-batch-final/decfit-0.1.0-macos-arm64-test.tar.gz`, 20,947,736 bytes, SHA-256 `735ef1cea36359ffc0a6b2584288f19aff5fd7888f84db81cc96b3caeeb41ff9`. CLI SHA-256 is `f64df51e016c9acabe9a75bd4340abbfa6df9a02068c410548682fd62fd55d36`. The wheel identity is still `7d122979a03f4e6519a2f9ed1c27dbf113789a4b7bb1ca63d343a9c85822d876`; the experimental Metal plugin is not among them.

Rust offline test 62 items passed, 0 failed, 1 real ORT test single column; release build passed, 49 TUI snapshots have been generated and verified. Added 5 queue test covering ownership and upper limit, no execution after queuing expiration, queue full, no serial response after bounded waiting, abnormal number of responses and recovery. The principles of fixed dependency locking, model assets, and no source code fallback remain unchanged.

## Public API, lifecycle and same-machine timing

Finally, the `f64df51e` package passed `scripts/validate_kev_batch_api.py` acceptance, and the controller exited 0 normally. Model assets are seeded after validation against a fixed manifest; the managed runtime is initially empty and prepared by the CLI under a profile that disables compiler execution. The installation uses existing locking dependencies and `--no-build`. This is a new runtime deployment test, not a model weight re-download test; previous full download acceptance retains the original build identity.

Each of the two models20Group,123A public request, the success result is consistent with the independent single request reference value by value.0.8BAll were successful in the first round;4Bhave6Queuing timeout return503, value-by-value consistency after serial retries, original503Remain in the record. Long tasks may exceed the queue's one second startup period and should be handled by the client503and try again, it cannot be assumed that any concurrent requests will be received.
Official Python SDK subset per model 42 items detected, 2 items skipped, 0 failed; this is not full protocol acceptance. Each model also confirms the workers belonging to this service through offline stop/restart, initiating 8 long input requests and then truly terminating the workers, bounding all requests 503, health degradation, and value-by-value recovery after restarting. Repeated uninstallation of this model cleans up the model and proprietary runtime, leaving no legacy services, workers or validation tickets. The script's alternative model uninstall check uses a model that does not exist at the time; a single column of the real installed model is isolated to avoid confusion.

The old CLI `0a8f6fbc` and the new CLI `f64df51e` use the same machine, the same input, the same number of barriers/threads and HTTP boundaries; each scenario warms up the state, and then measures the total completion time of 5 8 requests. All timing requests are verified value by value and succeed. The old service was tested first, the new service was tested second, and there was no parallelism with other GPU studies or benchmarks. The order of measurements is not randomized; system temperature and background load may still affect results.

| Models and fixed scenes| The total time consumption of the old version is P50 (ms)| The total time taken for the new version is P50 (ms)|
|---|---:|---:|
| 0.8B, 8 short state repeated requests| 715.74 | 568.31 |
| 0.8B, 8 medium state repeated requests| 721.32 | 542.45 |
| 0.8B, same code, different answer ID| 726.89 | 544.18 |
| 0.8B, 8 different question shapes| 845.68 | 784.22 |
| 4B, 8 short state repeated requests| 1732.76 | 818.28 |
| 4B, 8 medium state repeated requests| 1786.66 | 842.03 |
| 4B, same code, different answer ID| 1770.56 | 830.33 |
| 4B, 8 different question shapes| 2384.80 | 2168.31 |

Each single request is measured 10 times, and P50 is 31.74→34.68 ms for 0.8B, and 160.30→163.40 ms for 4B. Collection windows and batch protocols have a cost of approximately 3 ms. Fixed duplicate input gains do not generalize to arbitrary requests or to the entire model performance; the improvement across this set of workloads is about 7–9% for different problem shapes. Public HTTP data includes client thread and transfer costs and is not directly comparable to the timing of a standalone graph.

For complete original results, commands, installation and service logs, and SDK records, see Public Acceptance; for summary and P95, see Timing Summary. P95 is the nearest-rank of 5 total time-consuming samples, and the number of samples is very small.

## True overload isolation from uninstallation of installed models

`scripts/validate_kev_batch_overload.py` uses another empty runtime cache, seeds and completely prepares two fixed Kev models, and exits 0 normally under the final CLI and a profile that disables compiler execution. The 4B service received 64 concurrent long inputs: 1 were successful and matched value-by-value, 63 received 503, and the maximum HTTP time of 503 was 1,015.53ms. Short requests are restored value by value after overload. This test verifies bounded rejection and recovery, not a throughput benchmark.

Then the actual installed 0.8B was uninstalled twice to confirm that its exclusive runtime was deleted, while the 4B service PID, current environment integrity file SHA and real output remained consistent. Finally repeated uninstall of 4B, no managed workers, service status or verification tickets. For original commands, responses and logs, see Overload and Isolation Acceptance.

The third-party signature of Kev's upstream calculation method and Metal's research patch was added before final filing. The CLI and wheel hashes have not changed; the above two sets of public acceptance use the same f64df51e executable file. Previously, the 31f88448 archived identity was saved in package-manifest-checkpoint.json.
