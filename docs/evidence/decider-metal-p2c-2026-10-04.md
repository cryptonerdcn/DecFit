# P2-C: Decider Metal Numerical Study

[All docs](../README.md) · [简体中文](decider-metal-p2c-2026-10-04_cn.md)

The research started with 2026-10-04 and ended with 2026-10-05. Device limited to macOS 27 / Apple M4 Pro / 48 GiB.

## Results obtained

The hybrid computing path of **0.8B Q8 can retain the original CPU value. The full Metal path is still unresolved. The** hybrid path places 187 Q8 weights on the GPU, and the new Metal kernel quantizes the input and calculates the integer dot product; the CPU retains the original layer graph, loop state, other operators and readout. It's not a full GPU run.

**is currently not connected to the product.** In the same input exclusive timing, the hybrid path is 2.09–2.91 times slower than the CPU. It verifies numerical feasibility and has not yet resulted in effective acceleration; formal CPU runtime, recommendation, and READY status are retained.

The fixed CPU reference is deduplicated to form 54 cases and 242 rows. The input includes Chinese, Unicode/non-string JSON, multiple questions, isolated score, 255 options and the longest 3,042-token line. The maximum difference between the original logits, Torch probability and the actual repeated first row of the hybrid path is 0. The prompt/temperature/typed readout of the current Rust code also passes: 1,273 numeric fields are checked against the original threshold without failure. Original GPU hybrid result, Rust readout, Original comparator result.

The Rust comparator's float64 raw probabilistic diagnostic maximum difference is 6.04e-7, which comes from its softmax calculation being different from the Torch reference; does not indicate a difference in GPU logits. The typing threshold is still accurate and consistent for fields such as probability 0.0001, score 0.01, and usage; there is no relaxation of the threshold. Rust readout tests replay real research logits, not production HTTP, installation or service acceptance.

This result only applies to the native 0.8B Q8 research library. 2B v11 and 4B v2.1 official files use Q4_K/Q6_K without Q8 weights; new kernels do not apply. These two models only check the type, byte amount and SHA of the fixed GGUF in this round, and do not run GPU inference. Model Applicability.

## First deviations and corrections

The original fixed CPU/Metal 3 input and 17 rows have been reproduced: CPU logits and probability difference 0; Metal maximum probability difference 0.01338687539100647, consistent with the old experiment. Reproduction command.

The first 60 nodes of the shortest 31-token line are compared item by item as follows. Tracing will synchronize node by node and turn off Metal fusion, and cannot be used for performance conclusions.

| Location| Maximum absolute difference between original Metal and CPU| Full Metal difference after Q8 patch|
|---|---:|---:|
| Input embedding| 0 | 0 |
| First place RMS_NORM| 4.77e-7 | 4.77e-7 |
| First Q8 matrix, 190,464 values| 0.0435524 | 0 |
| first convolution| — | 9.54e-7 |
| First GATED_DELTA_NET| — | 8.34e-7 |
| This layer outputs Q8 matrix| — | 2.32e-5 |
| Next RMS_NORM| — | 0.00086616 |

Original node-by-node comparison, Correction after correction.

The fixed CPU ARM code quantizes the activation into Q8 by 32 elements, and uses nearest-even for conversion; each block first calculates the integer dot product, and then uses the float product of two half scales to perform a float FMA, and accumulates in block order. The original Metal uses floating point activation directly. Using **, the same CPU intermediate input** and the original GGUF Q8 block are recalculated independently, and the first matrices are all consistent bit by bit; after correction, the actual GPU first matrix is also consistent. This proves that the first matrix with the correction is not equal to the complete network that has been passed.

| Complete 17 line configuration| The maximum probability difference relative to the original CPU|
|---|---:|
| Original Metal| 0.0133868754 |
| New Q8 kernel, all Metal default| 0.0225238800 |
| New Q8 core, full Metal, F32 KV and closed fusion| 0.0189148784 |
| Only the Q8 is on the GPU, but the layer ownership is still on the GPU| 0.0079329610 |
| Only the Q8 weight is sent to the GPU and the original CPU layer image is retained.| 0 |

Full Metal corrected the first matrix, but the complete output was not improved. Tracking shows that other floating-point operators still have slight differences, which will expand after subsequent normalization and re-quantization; the final error has not yet been attributed to all operators one by one, and it cannot be claimed that there is only one switch left.

The first version of the hybrid solution marked the layer as GPU. `resolve_fused_ops` of the fixed library found that the fusion operator was actually on the CPU. Due to different devices, fused GDN was closed and changed to another calculation graph. The final solution uses public tensor buffer override, the **layer belongs to the CPU, only the Q8 weight is placed on the GPU**, and the CPU fusion graph is retained. This is a new effective control experiment, which is different from the old mixed experiment of "Q8 is put on the CPU and others are put on the GPU". The actual log shows that the Q8 Metal core is running, and also shows `offloaded 0/25 layers`; the latter is a layer attribute, and the hybrid execution cannot be called full CPU or full GPU based on this.

## Latency and resources

Timing boundaries are fixed token IDs to option logits, including state cleanup and synchronization; no tokenization, HTTP or typed readout. Each input is warmed up once, measured 5 times, and the results are checked bit by bit each time. CPU is tested first, mixed and then tested, the order is not randomized, and the system background load is not controlled. `timing-v1` overlaps with maintainer compilation/metadata scanning, data is retained but not used as a performance basis; only `timing-v2` is used for formal conclusions.

| Fixed input| tokens/options| CPU P50（ms） | Mixed P50 (ms)| Hybrid/CPU|
|---|---:|---:|---:|---:|
| First line of multiple questions| 31/2 | 45.32 | 132.07 | 2.91 |
| Unicode and JSON| 162/2 | 220.05 | 553.12 | 2.51 |
| 255 option| 1,956/255 | 3,074.60 | 6,491.39 | 2.11 |
| Approaching the first row in the status cap| 3,034/2 | 4,945.97 | 10,318.64 | 2.09 |

The last item only measures the first line of the request; for the accuracy of the complete three types and the longest 3,042-token line, see the 242 line suite. All timing outputs are also consistent bit by bit. Timing command, Sequential data and P50/P95. P95 is the nearest-rank of 5 times, which is not a tail delay guarantee.

The mixed graph retains 315 graph segments; the reserved compute buffer is GPU 1,958.13 MiB plus CPU 136.22 MiB, and the CPU baseline is 1,964.01 MiB. This is evidence of scheduling and distribution costs, and the proportion of each cost has not been measured individually. Each output of the current kernel is accumulated serially in blocks, and there is no production-level matrix partitioning and weight reuse; subsequent optimization must also retain the numerical order of each block of CPU FMA.

The peak RSS observed by the process are CPU 2,655,895,552 bytes and mixed 2,460,368,896 bytes respectively. This number does not include the explainable unified memory peak caliber and cannot be used to claim that hybrid is more memory efficient. The actual GPU/unified memory peak value is still `unknown`.

Cold start and process peak RSS include the additional step of the research tool building and then releasing the CPU context and are not a production cold start comparison; RSS is not equivalent to GPU or unified memory peak. The compute buffer in the log is a reserved amount and cannot be regarded as the actual peak value.

## Fixed identity and recurrence

The fixed source code file SHA is `1139dbb54509074b70893fab8554e3b079aa9f4d312058ce4018ef0019e3de12`; the 0.8B GGUF is `2665d08c1052b4e01dabcb08771d25579f6776f7066355e4a0ccc5f74e32d4a2`; the core library is `85f778f01d65ca9406af621ca9d74c22855a79c6548fdf00ce0119150ef4ba41`.
