# Release testing

[All docs](../README.md) · [简体中文](first-release-testing_cn.md)

Each acceptance is bound to the final archive, CLI SHA-256, source code identity, model and runtime version. Compilation, tool isolation, actual testing on the development machine, clean system, and signed entry are recorded separately and do not replace each other.

## Maintainer entry points

Use the complete package on the target system. The Mac and Linux runbooks and the Windows installation guide give the current build, package and entry commands. After installation, use the packaged CLI and the first-use guide. Record a full download separately from a run with prepared assets. [Mac runbook](mac-release-runbook.md) · [Linux runbook](linux-release-runbook.md) · [Windows installation](../platforms/windows-local-install.md) · [First use](../guides/getting-started.md)

Build the CLI with `cargo build --locked --release --bin decfit`. Keep the build record separate from complete-package, inference and entry results.

`prepare_first_release.py` checks the complete local archives, their files, and their common source and version. It always marks the local draft `publication_ready=false`. Before publishing, record the downloaded-entry and clean-system results, the trust checks selected for each entry, and approval to publish. [Distribution trust checks](../reference/security.md#publisher-authentication)

## Native package smoke

Use the CLI from the exact complete native package with its fixed, adjacent ONNX Runtime. On Windows use the packaged `decfit.exe`. Before timing the check, seed a dedicated private cache with the fixed official MiniLM INT8 assets for that host. Use a cache with no running service and a known unused loopback port. [Mac assets](../../assets/models/minilm-int8-onnx.json) · [Windows and Linux x64 assets](../../assets/models/minilm-int8-windows-onnx.json)

Save the following as UTF-8 in `rerank.json`.

```json
{"query":"How can I get a refund for a duplicate charge?","documents":["The weather is sunny today.","Contact billing to reverse the duplicate payment."],"top_n":1}
```

Replace the cache and port placeholders with the selected values. Replace `decfit` with the candidate CLI path. From the package directory, use `./bin/decfit` on Mac and Linux or `.\decfit.exe` on Windows.

```text
decfit --cache-dir "<test-cache>" --port <unused-port> --model minilm-l6-rerank-int8-onnx-cpu --device cpu --isolation managed --offline up
decfit --cache-dir "<test-cache>" --port <unused-port> --model minilm-l6-rerank-int8-onnx-cpu request --file rerank.json
decfit --cache-dir "<test-cache>" --port <unused-port> stop
```

The response must report `model` as `minilm-l6-rerank-int8-onnx-cpu` and contain exactly one result with `index` equal to `1`. The score value is unspecified.

The operator allows at most two minutes per host from `up` through successful `stop`. If the request fails, record the failure and still run `stop`. If the time limit expires, interrupt the run, record the failure, and clean up only the service owned by this cache as a separate action.
