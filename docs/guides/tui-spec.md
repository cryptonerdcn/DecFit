# Terminal interface

[All docs](../README.md) · [简体中文](tui-spec_cn.md)

## First deployment

Open `decfit` to start on Browse. The `>` cursor highlights the recommendation for the current task. `decfit --model <id>` selects a specific entry. If no model meets the policy, read the reason on Browse and check Detail.

![Model browser on an M4 Pro with Coba selected.](../brand/browse.svg)

| Page | Keys | Action |
| --- | --- | --- |
| 1 Browse | `↑` `↓` or `j` `k` | Select a model. Press `Enter` for Detail. |
| 2 Detail | `Enter` | Review the source, license, runtime, resource requirements and task limits. Continue to Deployment. |
| 3 Deployment | `Enter` | Deploy a `READY` model or retry after failure. |
| 4 Service | `a` | Send the task example. Press `Enter` or `Esc` to return to the connection details. |
| 5 Help | `1`–`5` or `Tab` | Select a page or move to the next one. |

Deployment checks the host, downloads fixed files, verifies SHA-256 and prepares the runtime. It displays the stage, bytes and elapsed time. A busy model can retry within the startup deadline. Success requires a verified device and actual inference for each declared endpoint. The Service page shows the device, local HTTPS address and a `request` command for the full JSON. To test extraction, select Extract and deploy a model with an extraction endpoint.

- `Esc` cancels active deployment. `q` cancels before exit. After successful deployment, `q` leaves the service running.
- `s` stops the service. `b` runs the benchmark. `l` shows logs. On failure, review the stage, error code and recovery step.
- `u` on Deployment stops and removes the selected managed model. Other models and shared tools stay in place.

## Find a model

Use `/` to search by name, family or backend. Press `Enter` to apply or `Esc` to clear. `f` changes the filter. `t` selects decision, rerank, classify, vision or extract. `g` changes the language. `p` cycles the required combinations of choice, noul and score in decision mode. `d` selects the preferred device or shows why it needs review.

`READY` and `ONE-CLICK` identify deployable configurations. `CANDIDATE` and `RESEARCH` show upstream options without installation. `REVIEW` identifies a host, task or deployment limit. `MOCK` is a placeholder. Task fit and integration are separate. A hardware match alone does not permit installation.

Press `r` to change the profile. Balanced uses the memory threshold and download size. Fastest needs comparable local measurements. Quality uses the exact labeled suite. Missing evidence stays unknown. See [selection](../models/model-selection.md) and [protection modes](../reference/worker-isolation.md).

## Import a request or compare models

Press `i` on Browse or Detail. Enter the path of a JSON request or labeled suite. A request opens the deployment plan without starting a service. Press `Esc`, select another model and press `v` to check its plan.

Press `c` on Browse to compare CPU models with the loaded suite. Decision mode prompts for a missing suite. Comparison runs one model at a time with a separate cache and port. Select a completed result and press `Enter` to open Deployment. Press `Enter` again to deploy. Use `Esc` to cancel and `c` to resume in the same session. The status message gives the directory for CLI resume. See [comparison](../models/task-comparison.md).

## Screen samples

[Browse](../tui/browse-80x24.txt) · [Deployment](../tui/deployment-80x24.txt) · [Help](../tui/help-80x24.txt) · [All screens](../tui/)

`decfit tui --snapshot browse` renders 110×36 characters. Add `--compact` for 80×24, `--snapshot-host mac|linux|windows` for a sample host or `--select <id>` for a model. `--snapshot service --sample-running --sample-response` uses fixed data. Samples make no inference requests. Update the [snapshots](../tui/) with `python3 scripts/generate_tui_snapshots.py --bin /absolute/path/to/decfit` after interaction changes. Check both sizes and verify deployment, cancellation, recovery, API requests, stop and removal on the actual platform.
