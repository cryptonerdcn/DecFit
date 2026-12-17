# Compare models with local task labels

[All docs](../README.md) · [简体中文](task-comparison_cn.md)

Use a matching complete DecFit package. A package must include its required fixed runtimes. The same commands apply to the accepted CPU bindings on macOS, Windows and Linux; binding and device support can differ.

Use your own labels to compare task results. A result applies to the exact cases, executable, host, device, model and runtime files. It does not establish general quality or calibrated probabilities.

The complete package can write a small, editable comparison suite. Its six synthetic support cases show the Choice, Noul and Score fields and labels. Generate it offline. Use your own cases and labels for decisions about a deployment.

```sh
decfit example --suite --output suite.json
decfit compare --suite suite.json --output-dir comparison-001 --json
```

The command checks task, language, device and host gates. It checks the current deployment plan and available-memory estimate before each model. It then downloads or reuses fixed assets, starts one model at a time, checks that each case fits without truncation, evaluates the labels and stops its comparison service. It uses a separate cache and loopback port. The normal cache service can continue to answer requests. Output and cache directories must be separate, including aliases and parent paths. Research entries stay visible in the job catalog and cannot install.

Omit `--models` to use the two smallest admitted CPU bindings, ordered by the existing memory policy and download size. The CLI uses CPU by default. An explicit global `--device` applies to all selected bindings. A failed or unknown input-preservation check prevents evaluation. Failed or blocked models stay in the result; the command returns a failure exit code.

In a running TUI, press `i` on Browse or Detail and enter the path to a labeled JSON suite. Press `c` on Browse to start the CPU comparison. When it finishes, select a completed result and press `Enter` to open Deployment for that model on CPU. Press `Enter` on Deployment to start the service. You can still provide the suite at startup with `decfit tui --suite <suite.json>`.

`Esc` cancels the comparison. `q` cancels it before exit. Press `c` again in the same TUI session to resume an interrupted job. The notice shows its directory for later CLI resume. The cache's `deployment-launch.log` has error details. If resume reports that the frozen inputs or execution files changed, start a new TUI session for a new job. TUI `--profile`, `--task`, `--language` and `--decision-type` values also apply to the interactive mode.

## Import CSV or JSONL

Supply one question in `question.json`:

```json
{"type":"choice","instructions":"Choose the sentiment.","criteria":{"positive":"Positive","negative":"Negative"}}
```

CSV has a header and one labeled case per row:

```csv
id,text,label,language,rationale
first,"I am happy, today",positive,en,User supplied label
second,This is bad,negative,en,User supplied label
```

```sh
decfit compare --input labels.csv --question question.json \
  --models decima-base-clean-int8-onnx-cpu,decima-base-clean-fp32-onnx-cpu \
  --output-dir comparison-002 --json
```

JSONL uses the same keys. `state` can preserve an object or array:

```json
{"id":"first","state":{"message":"I am happy"},"label":"positive","language":"en","rationale":"User supplied label"}
```

Each row needs exactly one of `text` or `state`, and a `label`. Optional fields are `id`, `language` and `rationale`. Unknown fields, duplicate IDs, missing labels and unknown choice labels fail. The default language is `en`; `--language` changes that import default. CSV accepts UTF-8, quoted commas/newlines, escaped quotes and a UTF-8 BOM. JSONL must contain one object per nonempty line. Choice labels must exactly match a criterion name. Noul labels accept a boolean or `yes/no`, `true/false`, `1/0`. Score labels accept a zero-based index or exact level text from an array of criteria. Exact level text is checked first, then a string is parsed as an index. CSV labels are strings: with levels `["1","2"]`, CSV `1` selects level `"1"` at index 0. JSONL `"label":1` explicitly selects index 1 (level `"2"`). The importer does not infer labels from model output.

## Cancel, resume and share

```sh
decfit compare --output-dir comparison-001 --cancel --json
decfit compare --output-dir comparison-001 --resume --json
```

`Ctrl-C` also cancels. Cancellation keeps fixed assets and completed reports. Resume checks the frozen input hash, executable, host, CPU environment, model manifests, completed report hashes, current model/runtime bytes and active runtime generation. A changed identity requires a new directory. If you supply input or models on resume, they must match the frozen data and model order. Only one process can update a job. A foreign directory is never treated as a comparison job.

`summary.json` is the shareable result. It excludes raw cases, case IDs, the user suite name, local paths, host fingerprint and raw error messages. Review it before you share it: language, model, hardware class and aggregate results remain visible. `suite.json`, `reports/`, `comparison-job.json` and logs contain private inputs or local details. Keep those files local. `--json` writes one JSON result to stdout; progress and detailed failures use stderr. No upload is part of comparison.

The shortlist uses Pareto comparison: Choice/Noul error and Brier, plus normalized Score MAE. There is no weighted total. A unique winner requires at least two completed models and no metric tradeoff. Missing models have unknown task quality. Per-case HTTP P50/P95 use different cases once each; they are observations, not a stable repeated-workload benchmark. Use `bench` for a matching repeated workload.

## Keep calibration and holdout requests separate

```sh
decfit task-split --suite labels-suite.json --output-dir task-partitions \
  --holdout-percent 30 --seed experiment-001 --json
decfit compare --suite task-partitions/holdout.json --output-dir holdout-comparison --json
```

`task-split` groups equal normalized requests, even when IDs, languages, rationales or JSON object order differ. Equal requests with conflicting labels fail. A seeded SHA-256 order assigns whole groups to `calibration.json` or `holdout.json`. The percent applies to request groups, so case counts can differ. Both files record disjoint group inventories; evaluation checks them. Protocol rejection fixtures stay in the original suite and are not partitioned. Do not split a partition again.

Add `--group-by-state` when several cases use the same document or message with different questions. All cases with the same normalized `state` stay in one partition. Labels for different questions may differ. Conflicting labels for identical requests still fail. The percentage now applies to states. This check groups exact normalized values. It cannot detect paraphrases, translations or related documents.

DecFit does not fit a temperature or select a threshold. Use the calibration partition for a separate fitting procedure, if needed; keep the holdout labels out of that procedure. The split records local request separation. It does not prove that a model has not seen similar training examples or that related templates are independent.

Evaluation reports include errors by language/type, wrong case IDs in the private report, high-probability errors at 0.9, and fixed threshold coverage/error curves. Choice uses the selected label probability. Noul uses the probability of the class chosen at 0.5. Score uses the probability of the argmax ordinal level and exact-level errors; expected-score MAE stays separate. Model entropy/concentration `confidence` is not used as calibrated correctness.

Each curve gives accepted counts and a Wilson 95% reference interval for the error rate. Zero accepted observations have an unknown rate and interval. Small samples remain uncertain, including zero observed errors. These intervals assume binomial observations; shared templates, authored labels and local holdout cases do not establish future error rates or a safe threshold.

## Apply observed memory and latency budgets

Optional `compare --max-memory-mib 4096 --max-latency-ms 100` limits admission to the task shortlist. Raw task metrics remain available for all completed models. Every exact suite request must have a matching current repeated-workload observation that meets each requested budget. A missing observation is `unknown`; an observed excess is `exceeds`. Both states exclude that model from the shortlist. At least two measured models must also pass the budget gates before a unique quality winner can be reported. With no budget, comparison does not run extra benchmarks.

To collect an observation, deploy the model, save the case's `request` object as `request.json`, then run:

```sh
decfit bench --request request.json --iterations 10 --warmups 2 --json
decfit --model decima-base-clean-int8-onnx-cpu plan --request request.json \
  --max-memory-mib 4096 --max-latency-ms 100 --json
```

Repeat for the other model and each different suite request that needs a budget. The request may omit `model`; if present, it must name the running model. `--request` and `--workload short|long` are mutually exclusive. Custom records use `custom-v1` and the exact request hash. They do not enter the default short-workload speed ranking. At least ten successful timed samples and one explicit warmup are required for budget evidence. The benchmark saves the raw request and observations in the local private record. `--json` prints one result with its saved record path.

Budget checks require the same build, host, device, fixed model/runtime identities, execution environment, endpoint and exact request hash. Measured warm HTTP P50 is not a deadline guarantee. Sampled process residency is not an enforced cap, an exclusive peak or a future upper bound. An incomplete resource sample remains unknown. The single pass through different evaluation cases is never used in place of this evidence. Budgets are frozen in a comparison job; a different budget needs a new directory.

Shareable language groups are limited to the catalog tags `en`, `zh`, `ja` and `multi`. Custom language group names stay in the private report.

## Extraction uses its own task and endpoint

For a binding that declares extraction support, use `recommend --task extract` or cycle the TUI task to `extract`. `api-example --task extract --json` gives its request and `/v1/extract` URL. Extraction questions explicitly use `type: span` or `type: set`. Do not mix them with Choice/Noul/Score in one request.

A custom `bench --request extract.json` and `plan --request extract.json` select the declared extraction endpoint only when every question has an extraction type. They validate its strict request contract. The benchmark checks span text against half-open Unicode codepoint offsets and checks Set labels/probabilities. The private benchmark record keeps this endpoint separate from System One. CNS task comparison and its labeled quality metrics still cover only Choice/Noul/Score.

Cancellation is checked between fixed asset hash/copy operations and between strict request checks. One active synchronous hash/copy or tokenizer check finishes before cancellation can proceed. Download and HTTP waits use the existing asynchronous cancellation path. Completed fixed files remain available for resume.
