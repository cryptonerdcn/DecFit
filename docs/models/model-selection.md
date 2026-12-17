# Model selection and capability data

[All docs](../README.md) · [简体中文](model-selection_cn.md)

DecFit selects an executable binding for a task and a language scope. A binding combines one model with a runtime, precision and device policy. A listed research binding can describe upstream suitability. It cannot install through DecFit until its managed deployment and acceptance gates pass.

Use the existing task filter. For an exact System One requirement, repeat `--decision-type`:

```sh
decfit recommend --task decision --decision-type choice --decision-type score --json
decfit recommend --task rerank --language chinese --json
```

The first command requires both `choice` and `score`. The optional values are `choice`, `noul` and `score`. Without this filter, the decision task keeps its existing `choice` requirement. The other tasks remain `rerank`, `classify` and `vision`; they use their separate APIs. `--decision-type` with a different task is rejected.

The TUI uses the same selection policy. Press `p` to cycle through the seven nonempty primitive combinations and back to the default. This key sets the task to decision. Press `t` to change the task and clear the primitive filter. These controls add no required setup step. Snapshot commands accept the same repeated filter.

Each catalog binding now declares its primitives, input modalities, language scope and source, request limits, devices for each OS, precision and integration state. `ModelManifest` continues to identify fixed downloadable model assets. It does not certify a runtime or an inference result. `BindingSpec` supplies the contract and device scope. `SelectionFit` records whether the requested task, primitives, language and host gates match.

Unknown IDs get no default primitives, endpoint or language coverage. A known binding with an unknown language scope cannot be selected automatically when a specific language is requested. Task and language mismatches remain visible with a reason. `--language any` applies no language restriction; it does not assert multilingual support. A checkpoint language scope does not prove task accuracy or calibration.

Detail screens show primitives, input, execution device scope, precision and limits. A missing bound is `unknown`, never unlimited. The JSON capability data records the source of decision limits. Native Laya uses a 1024-token row budget, a 256-token head budget and up to 48 text tokens per option before further budget adjustment; its tokenizer can truncate. The head budget is shared by question text and options. It is not a separate question limit. Decider and managed Kev branches use the recorded 3072-token state and 4096-token row bounds. Unknown counts stay unknown. Specialist pair/request bounds and the managed single-image Vision limits remain separate contracts. Research routes do not inherit managed limits merely because their names resemble an integrated route.

Device scopes state which backend the binding describes on each OS. Installation still requires the existing platform and evidence gates. A research CUDA row does not make CUDA available on its CPU sibling. MLX, Core ML and MPS evidence does not certify Windows or Linux. A reported precision is a binding fact, not numerical equivalence with another precision. Unverified precision is `unknown`.

The profiles retain their present meaning:

- Balanced selects the lowest conservative RAM gate, then the model download size, among eligible bindings. It is a resource policy.
- Quality compares the exact local labeled suite when `--suite` is supplied. It retains metric tradeoffs and leaves general quality/calibration unknown. See [task-suite selection](task-suite-selection.md).
- Fastest needs at least two eligible local measurements with the same workload, endpoint and timing boundary. Its winner applies only to that measured scope.

This metadata change adds no inference route and promotes no research binding. Existing API, device and model acceptance records keep their original scope. Source tests and deterministic renderer snapshots verify policy and presentation; they do not replace real inference acceptance.
