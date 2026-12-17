# Local benchmark and evaluation evidence

[All docs](../README.md) · [简体中文](benchmark-evidence_cn.md)

`bench` measures a running, owned DecFit service. It does not install a model or start a service. The default keeps the short probe and ten timed requests, with two explicit warmups. Use separate records for short and long workloads:

```sh
decfit bench --iterations 30 --warmups 2 --workload short
decfit bench --iterations 30 --warmups 2 --workload long
decfit bench --history
decfit bench --history --summary
```

The last two commands only read local records. Raw history can contain local asset paths, a host fingerprint and error text. `--summary` emits a bounded view that omits those fields. It does not upload or publish data.

Schema 2 saves each run as a new file under the managed cache's `benchmarks/history/` directory. The name uses a timestamp and random suffix, and creation refuses to overwrite a file. Old flat benchmark files remain readable as historical evidence. They cannot rank because they lack the required execution identity and ordered raw samples.

Each run records model and runtime asset hashes, model revision, CLI build hash, actual device, binding precision, host, workload ID, model-independent request hash, endpoint, timing boundary, explicit warmups, ordered sample times, quantiles, response usage/hash, failures and queue observations. Separate model, base, adapter, head and calibration containers are identified where their roles are known. Fused containers keep a joint identity. Unknown component roles or calibration facts stay unknown.

Measurement checks the installed model manifest and hashes the actual files before timing. The live health response selects the actual runtime path and generation. A successor from `active.json` is not substituted for the generation used by the service. The benchmark verifies a generation inventory where available. The check follows the inventory writer: the known native-library namespace uses its exact library/link list and platform checks; full-generation inventories use an exact whole-file comparison. Both forms keep all runtime asset hashes and the actual loaded path in the record. Unknown inventory formats do not receive the native-library exception. An external runtime, an incomplete inventory or an unavailable identity remains unknown and cannot rank.

`/health` now includes execution settings. Native Laya reads optional live llama.cpp context getters for threads, context and batches after a successful load, then keeps an immutable snapshot. Health checks read this snapshot without waiting for the inference lock. Missing getters stay unknown. ONNX records the successfully created CPU session's thread count, sequential execution and request batch policy. Other workers use an unknown default until they provide equivalent evidence. Precision comes from the binding whose fixed model assets were verified; it does not prove numerical equivalence with another precision.

To keep selection useful, ranking rechecks the active generation, all runtime bytes and small model/configuration assets. Large model weights use the hash receipt from the measurement, provided their size and modification time have not changed. This is a local cache trust assumption, not protection against an adversary who can alter bytes and preserve metadata. A changed receipt, file metadata, runtime hash, active generation, build, host, precision, thread environment or request excludes the corresponding record. Re-run `bench` after a change or when full byte verification is needed. The CLI reads history and hashes its own executable once per recommendation call.

The long workload extends only fixed input text. Laya checks its installed tokenizer and head budgets before sending a request; a workload that would truncate is saved as a preflight failure. Decider uses its exact strict request plan. ONNX uses its installed tokenizer with truncation disabled and checks pair/request bounds. The existing strict workers retain their overflow rejection. Unknown input preservation cannot enter a speed ranking. The benchmark does not silently shorten a request to make routes comparable.

Warm latency starts before HTTP request serialization and ends after response parsing and basic contract checks. Samples retain execution order; quantiles use a sorted copy. A failed request records its phase, index and elapsed time. It stops the run and leaves the raw failure record. Warmups, installation, process startup and inference validation are outside the warm boundary. Where a server has a linked successful deployment operation, its stage times are recorded separately. Those stages do not isolate model load or the first HTTP call, so unsupported isolated metrics stay unknown. Resource values retain the existing collector's process scope; they are not exclusive model peaks.

Fastest uses only current, eligible schema 2 short-probe records with complete identities and at least ten valid timed samples. It needs at least two bindings with the same request, endpoint, workload, host and boundary. Long workloads remain separate history and do not replace the default short-probe comparison. Damaged records and mixed workloads cannot produce a winner. Balanced remains a conservative resource policy. Quality without a supplied task suite remains unknown; exact local labels can feed [task-suite selection](task-suite-selection.md).

For acceptance, preserve at least 30 timed warm requests per workload. For a controlled two-binding comparison, use three rounds and alternate execution order. These are observation counts, not development time estimates or proof of a stable P95. Keep installation/download, startup validation and warm latency separate.

See [task comparison](task-comparison.md) to measure answers against your own labels.
