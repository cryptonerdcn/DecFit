# Failure codes and recovery

[All docs](../README.md) · [简体中文](diagnostics_cn.md)

DecFit attaches a diagnostic to a failed managed operation. The CLI, TUI and operation JSON use the same code and next action. `decfit doctor --json` also reports selected-model cache and runtime checks. These doctor checks read files and verify identities. They do not install assets, start a service, or remove files. No diagnostic is proof of model quality or successful inference.

A diagnostic has `code`, `stage`, optional `model_id`, `message`, `retryable`, `next_action` and `repair_scope`. The message keeps the underlying error chain. `retryable=true` means that a retry can be useful after the stated action or wait; it does not start an automatic retry. `false` means that repeating the failed request alone is insufficient. `null` means that a safe retry policy is unknown. The repair scope describes the next action, not a new removal permission.

| Code | Verified condition | Next action |
|---|---|---|
| `port_in_use` | The selected port has another listener, or the OS returns address-in-use | Select a free `--port`. Do not stop a process that DecFit does not own. |
| `runtime_missing` | The required managed runtime or bundled file is absent | Run `decfit up` with the same model, device, cache and port options and network access. A missing bundled archive requires the complete matching precompiled package. |
| `runtime_integrity` | A runtime inventory, hash, or activation check fails | Run the same `decfit up` command to use the existing verified repair path. If the bundled archive is damaged, reinstall the complete matching package. |
| `runtime_incompatible` | A fixed runtime fails a system or loader compatibility check | Use a precompiled package and backend verified for the detected OS, architecture and ABI. User build tools are not a repair path. |
| `unsupported_platform` | The current OS or architecture has no verified product path | Use a supported platform and matching package. |
| `unsupported_binding` | The selected model has no integrated route on this platform | Choose an integrated READY binding. Research candidates require separate acceptance. |
| `unsupported_device` | The selected binding does not accept the requested device | Choose a verified device for that binding. CPU is available only where the binding supports it. |
| `insufficient_disk` | A measured disk budget fails, or the OS reports full storage | Free cache-volume space or select another writable cache directory. |
| `insufficient_total_memory` | Detected total RAM is below the binding admission gate | Choose a smaller verified model or a host with more total RAM. Closing applications does not change total RAM. Admission estimates are not measured peak use. |
| `insufficient_memory` | The OS reports out-of-memory during an operation | Release available memory or choose a smaller verified model. |
| `cache_not_writable` | The operation cannot create or open its cache directory | Correct access or select a writable cache directory. |
| `cache_incomplete` | Required fixed assets are missing, invalid, or not verifiable | Retry the same `decfit up` command with network access and without `--offline`. Valid files and usable partial downloads are reused. |
| `operation_busy` | An existing operation holds the cache lock | Wait for that operation. Do not remove its lock. |
| `cancelled` | The operation received an explicit cancellation signal | Press Enter or repeat the command to resume. Valid assets and usable partial downloads remain. |
| `request_busy` / `queue_timeout` | Capacity is full, or a request did not start before its queue deadline | Wait or reduce concurrent requests. This response alone does not mean that model health is degraded. |
| `request_timeout` | A started request exceeds its result wait | Check `/health` before retrying. An owned service can be restarted with the same `decfit up` command if health is degraded. |
| `service_degraded` | Model health reports unavailable, or a managed worker/transport has failed | Run the same `decfit up` command to restart the owned service, then check a real task request. |
| `unknown` | No typed check establishes a cause | Keep the error and log, and inspect `decfit doctor` with the same options. No automatic repair is established. |

The classifier uses typed failures and specific OS error kinds. It does not infer a cause from words such as “memory”, “missing”, or “cancelled” in an arbitrary error message. An unclassified worker failure remains `unknown` even if it returns HTTP 503.

API failure responses keep their existing HTTP status, `error` and `detail` fields. A typed runtime failure adds a top-level `diagnostic`. A busy service still returns HTTP 503 and can retain healthy model state. A degraded `/health` response adds `diagnostic.code=service_degraded`; the health HTTP status remains unchanged. These fields do not replace the real task inference check.

Recovery uses the existing `up`, pinned asset checks, runtime generations and process ownership. It does not introduce a separate repair engine, source-build fallback, driver change, or permission to remove another model. Normal runtime provisioning can reuse a verified cached archive in offline mode. If offline provisioning fails, the diagnostic retains the established missing/integrity condition for that runtime.

The generated Windows PowerShell example reads the diagnostic with built-in JSON support. An explicit `retryable=false` stops immediately and shows `next_action`; it does not restart a service. An older response with no diagnostic keeps the existing bounded HTTP retry policy. The POSIX curl example exposes error bodies. Its bounded HTTP retries are a general fallback, so follow a non-retryable diagnostic's action instead of repeating it.
