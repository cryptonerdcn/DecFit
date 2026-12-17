# Select a decision model with your own task labels

[All docs](../README.md) · [简体中文](task-suite-selection_cn.md)

For automatic deployment, switching and evaluation, use [guided task comparison](task-comparison.md). With a suite, the TUI `c` key starts that flow. The manual commands below remain available.

DecFit compares the exact supplied labels on the tested host. It does not produce a general model ranking or prove calibration.

Use a schema-version-1 JSON suite. Run `decfit example --suite --output suite.json` for an editable format example. Each case needs a unique `id`, a language code such as `en`, `zh` or `ja`, a label `rationale`, a System One `request`, and an `expected` answer for each question. Requests must omit `model`. Choice labels must name an option. Noul labels are booleans. Score labels are zero-based level indices. `rejections` contains requests with expected 4xx status codes; it can be empty.

Run the same suite against each model that you want to compare:

```sh
decfit --model decima-base-clean-int8-onnx-cpu --device cpu up
decfit eval --suite my-tasks.json --output int8-results.json
decfit --model decima-base-clean-fp32-onnx-cpu --device cpu up
decfit eval --suite my-tasks.json --output fp32-results.json
decfit recommend --profile quality --suite my-tasks.json --json
```

Model deployment still checks integration, hardware, fixed assets and actual inference. Both Decima bindings passed native CPU acceptance on the recorded Mac, Windows and Linux hosts. See the [three-platform record](../evidence/decima-clean-cross-platform-2026-10-23.md). Use the platform support matrix for every other model. A failed contract check saves the requested report, returns an error and removes that model's matching cached evaluation.

The output keeps accuracy and Brier scores for Choice/Noul, and normalized mean absolute error for Score. Lower Brier/error is better. A Brier score alone does not establish calibration. With at least two current measurements, Quality gives one winner only when it is no worse on every included metric and better on at least one. Otherwise it retains the models with metric tradeoffs in `comparison_scope.shortlist`. It does not create a weighted quality score. Models without measurements remain visible and appear in `unmeasured_eligible`.

`--language chinese`, `english` or `japanese` uses only that language's cases. `--language multilingual` requires more than one language and compares each language's metrics separately. A suite without the requested language cannot supply a quality winner. The result describes the supplied cases and labels. It does not show that the labels are correct, held out from training, or representative of later traffic.

Each cached evaluation must match the exact suite bytes, current CLI binary, complete model manifest, device, host fingerprint, OS version, CPU, RAM, runtime asset identity and CPU-thread environment. Counts and metric ranges must also match the suite. A new build, another host, another precision or an edited suite requires new measurements. General model quality, calibration and unmeasured memory values stay `unknown`. Removing a model removes its evaluation cache and keeps other models' records.

For the TUI, run:

```sh
decfit --device cpu tui --suite my-tasks.json
```

Press `r` to select Quality. `SUITE` marks the measured shortlist in Browse. Detail shows the local task metrics or states that the selected model has no current result. Ordinary selection and deployment remain available. `--suite` cannot be combined with a mock snapshot.

The requested evaluation report contains raw inputs and answers. The recommendation cache under the selected DecFit cache stores provenance and metric summaries; it omits raw case inputs. Neither is sent to a community service. Speed selection remains separate: `bench` measures the fixed request, and Fastest needs comparable current local timings.

The supported text request has `model`, `state` and `questions`. A question has `type`, `instructions` and `criteria` (`options` is an alias). Unsupported fields return an error. In particular, the service does not silently accept upstream-specific `long`, `ordinal` or `over` extensions. Model-specific limits and execution details are available from `/v1/models`.
