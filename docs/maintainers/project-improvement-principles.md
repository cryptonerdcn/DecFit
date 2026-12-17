# Project improvement and research principles

[All docs](../README.md) · [简体中文](project-improvement-principles_cn.md)

Confirmed by the user on 2026-10-01. This is the authority for later improvements, reference research, and technical choices. New user instructions take precedence. Distribution and interaction still follow the [runtime policy](runtime-distribution-policy.md) and [TUI specification](../guides/tui-spec.md).

## Three independent directions

A clear gain in any one direction can justify work. A proposal that affects several directions must state gains and costs for each.

### 1. Easier user operation

Reduce the steps, required knowledge, and recovery cost from finding a suitable model through selection, installation, use, API access, maintenance, and removal. Improve DecFit's own product flow, or adopt infrastructure that directly improves it.

Focus on hardware/environment detection, clear recommendations and limits, automatic fixed-asset deployment, progress, cancellation, retries, logs, offline use, simple API access, updates, and safe removal. Ease of use also requires understandable results, recoverable failures, and reliable defaults.

Measure task steps, first-use success, time to a usable API, recovery steps, and user mistakes. A formal one-step installation must not leave compiler, Python, or package-manager preparation to users.

### 2. More model coverage

Offer more decision models that fit actual hardware and tasks. Coverage includes languages, tasks, input types, context lengths, resource budgets, quality, and licenses. Count multiple execution routes for one model separately.

Identify model family, checkpoint, runtime binding, actual device, integration state, and evidence separately. Model cards and theoretical base-model support are research leads. Actual coverage requires fixed-asset deployment, the three decision types or the explicitly supported API, device checks, restart, and removal. Keep unintegrated candidates visible when sources show they can run.

Explain which unmet need each model addresses. Check versions, sources, licenses, resources, and maintenance costs. Report candidate, binding, and tested-model counts separately. Use `unknown` where representative quality, calibration, or performance evidence is absent.

### 3. Better infrastructure

Research and adopt general infrastructure that improves speed, base-model coverage, platform support, architecture, or reliability. Other capabilities also qualify when they have a clear product gain.

This includes inference runtimes, hardware backends, quantization, model formats and conversion, caching, batching, resources, process/service lifecycles, distribution, updates, protocols, and validation. Trace candidate dependencies to the upstream infrastructure that supplies the capability. Check maintenance, interfaces, support scope, and license.

Infrastructure work can deepen existing libraries, reuse shared functions, upgrade verified versions, remove duplicate code, or remove redundant dependencies. Check existing DecFit capabilities and actual gaps before adding a dependency. Popularity, maintenance history, and ecosystem help initial selection. Actual capability, integration/distribution cost, validation, and future upkeep decide adoption.

Verify each OS, architecture, ABI/minimum system, backend, model, and entry point separately. Library support, a compiling CLI, or a precompiled package does not prove DecFit inference on a platform. Performance comparisons must record input, precision, device, timing boundary, cold/warm state, cache, concurrency, and resource use.

Judge architecture and reliability by less duplicate configuration/runtime code, clear responsibilities and interfaces, replaceable implementations, bounded waits, failure isolation, and predictable cleanup/recovery. Fewer lines or dependencies alone do not prove greater reliability.

## Assess gains by direction

A runtime can improve ease of use, coverage, and speed together. Research can focus on one direction or compare several.

For ease of use, inspect user steps, completion, and recovery cost. For coverage, inspect new tasks/hardware, real availability, and quality evidence. For infrastructure, inspect speed, resources, platforms, architecture, and upkeep. State verified and unknown parts.

Correctness, licenses, distribution, and acceptance still follow AGENTS.md and the relevant specifications. This document sets directions, not new admission requirements. It does not require every proposal to improve all three.

## Required research conclusions

Use detail appropriate to the task. Answer:

1. What improves: which direction, user problem or architectural gap, and current baseline?
2. Where capability comes from: model, model adapter, general runtime, or product flow? Does DecFit already use that infrastructure?
3. Whether it is worthwhile: expected gains, integration/upkeep costs, license/support limits, and alternatives. Separate inference from measurements.
4. How to assess gains: suitable observations or controls. Separate expected from verified improvements.
5. What to do: adopt, deepen existing infrastructure, research further, defer, or reject. Give reasons and unknowns.

Research and implementation follow task authorization. Research may give concrete implementation advice. Actual changes follow the user request and existing permission. This policy adds no approval flow.

## Security revision defaults

Confirmed by the user on 2026-11-01. These defaults apply to future development and security-related revisions. They guide design choices; they do not change current runtime behavior or declare an existing issue repaired.

> Apply sufficient, proportionate protection against credible risks while preserving simple operation, efficient inference, model and platform coverage, and maintainable development. Accept and record reasonable remaining risk.

1. **Keep the product goal.** Protect user data, user authorization and reliable operation. Assess costs in user steps, performance, size, compatibility and code complexity. A material loss of capability or a large development burden is a product decision: explain the tradeoff and alternatives before adoption. Existing security controls are implementation choices that can be retained, simplified, replaced or withdrawn.
2. **Act in proportion to risk and evidence.** Consider impact, realistic reach and likelihood together. Give priority to credible serious risks; actual harm need not occur first. Unknown coverage or a theoretical possibility alone does not justify a new deployment block. Where a block is necessary, limit it to the affected scope and state how operation can resume. Lower-impact risks may be accepted or deferred.
3. **Use the smallest sufficient design.** Prefer mature shared mechanisms and automatic handling. Keep checks at the relevant trust boundary and repeat them when relevant inputs or trust conditions change. Avoid duplicate validation, special cases and frequent-path work that add little protection. Keep security details out of normal user operation where the product can handle them.
4. **Take reasonable supply-chain responsibility.** Choose dependencies on a stated basis; keep their source and version traceable; automate identity and integrity checks; and retain the ability to identify, stop using and replace affected versions. Verification scope should follow actual dependencies. Accept that a previously unknown malicious official release can pass these checks. Do not require proof that every recursive upstream component is benign.
5. **Match verification to the change.** Verify the affected behavior and relevant product costs. Reuse valid evidence and add focused regression tests for concrete failures. More tests or gates are not an objective. Unrelated code or test changes must not force a repeat of an unchanged dependency judgment. Keep measured results, inferences and unknowns distinct.
6. **Set a scope and a stopping condition.** Finish when the agreed work and proportionate verification are complete, or remaining risks are explicitly accepted or deferred. Record lower-impact findings outside that scope as backlog; do not automatically start another full repair/review cycle. New evidence of a credible serious risk, or a new user instruction, can justify reconsidering the scope. Zero vulnerabilities and zero unknowns are not completion criteria.

A short explanation of risk, benefit, cost and verification limits is sufficient. These principles add no forms, approval layers, fixed review counts or arbitrary time limits. Routine low-impact work continues under existing authorization. Statements about current controls and historical acceptance remain evidence, not a requirement to retain every past design choice.
