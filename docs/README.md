# DecFit documentation

[DecFit](../README.md) · [简体中文](README_cn.md)

## Get started

| I want to… | Start here |
| --- | --- |
| Try the rhythm game | [Play DecFit Beat or run Coba on your CPU](guides/beat.md) |
| Install and run a model | [Quick start](guides/getting-started.md) · [One-command installation](guides/one-line-install.md) |
| Use the terminal | [Keys and screens](guides/tui-spec.md) · [Error codes and recovery](guides/diagnostics.md) |
| Use my own data | [Compare models](models/task-comparison.md) · [Select a model for a task suite](models/task-suite-selection.md) |
| Check a model before download | [Hardware and task selection](models/model-selection.md) · [Input limits and discovery](models/request-fit-and-discovery.md) |

## Connect an application

- [Local API access and authentication](reference/local-api-security.md) · [Task endpoints and request examples](reference/specialist-api.md)
- [Worker isolation](reference/worker-isolation.md) · [Platform differences](reference/worker-isolation-platforms.md)
- [Security controls and limits](reference/security.md) · [Report a security issue](../SECURITY.md)

## Check platform support

| System | Supported configurations | Development | Packaging and installation |
| --- | --- | --- | --- |
| macOS · Apple Silicon | [macOS support](platforms/mac-support-matrix.md) | [Mac setup](maintainers/mac-development.md) | [Mac release](maintainers/mac-release-runbook.md) |
| Windows · x64 | [Windows support](platforms/windows-support-matrix.md) | [Windows setup](maintainers/windows-development.md) | [Installation and rollback](platforms/windows-local-install.md) · [Package authentication](platforms/windows-package-authentication.md) |
| Linux · x86-64 | [Linux support](platforms/linux-support-matrix.md) | [Linux setup](maintainers/linux-development.md) | [Linux release](maintainers/linux-release-runbook.md) |

## Read test results

Start with [local benchmarks](models/benchmark-evidence.md). The records below apply to the builds and devices in each report.

- [Decima on three platforms](evidence/decima-clean-cross-platform-2026-10-23.md) · [Results in JSON](evidence/decima-clean-cross-platform-2026-10-23.json)
- [Decider on Windows CPU and CUDA](evidence/windows-decider-options-2026-10-05.md) · [Decider 0.8B build record](evidence/decider-0.8b-provenance-2026-10-03.json)
- [Decider Metal numerical study](evidence/decider-metal-p2c-2026-10-04.md) · [Metal and Kev batch checks](evidence/metal-safe-batch-m4pro-2026-10-03.md)

## Maintain DecFit

- [Repository rules](maintainers/repository-policy.md) · [Project principles](maintainers/project-improvement-principles.md) · [Terminal snapshots](tui/)
- [Runtime distribution](maintainers/runtime-distribution-policy.md) · [Fixed downloads](maintainers/maintainer-downloads.md) · [Build provenance](maintainers/build-provenance.md) · [Release checks](maintainers/first-release-testing.md)
- [License](../LICENSE) · [Third-party notices](../THIRD_PARTY_NOTICES.md)
