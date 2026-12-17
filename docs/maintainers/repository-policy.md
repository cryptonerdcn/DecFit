# Repository files and commit policy

[All docs](../README.md) · [简体中文](repository-policy_cn.md)

Put plans and task records in `.planning/`. Put development notes, host addresses, SSH accounts, personal directories, and raw connection logs in `docs/local/`. The local maintainer entry is `docs/local/development.md`. These paths stay local and are not committed. Other files in `docs/` hold product specifications, general instructions, research conclusions, and public acceptance results.

`AGENTS.md` and `AGENTS_cn.md` also stay local. The English file is the local agent instruction entry. The Chinese copy preserves the original constraints.

Create each plan in `.planning/<task>/` and archive it there. To publish a conclusion, write a separate document that can be read without the local plan. Keep plans and private files out of staged changes.

Set this repository's Git author and committer to `cryptonerdcn` with `97042744+cryptonerdcn@users.noreply.github.com`. Before a GitHub command, confirm the active `gh` account is `cryptonerdcn`. Use `gh api user --jq .login` if needed. Keep commit subjects and messages primarily in English.

Use English as the main documentation language. A Chinese document uses the `_cn.md` suffix and has a complete English counterpart without that suffix. Keep reference inputs, API examples, raw evidence, and identifiers in their original form.

After a history rewrite, do not push an old checkout directly. Save local work, fetch the new history, and recheck out or transplant required changes. Commit hashes in old build reports still identify the source actually tested. Do not relabel them as acceptance of a new hash.

## Test and gate limits

Keep tests and gates general, basic, and necessary for a DecFit requirement. Defensive programming is prohibited. For a proposed new test or gate, return the proposal for reassessment ten times before admission. Each reassessment must identify the project requirement, the evidence for the check, the existing checks that overlap, and the cost of the smallest useful alternative. Record these decisions in the local plan. Prefer deleting duplicate checks and reusing the tests that exercise the normal entry point.

The combined limit is **6,401 physical lines**, including comments and blank lines. Within that total, tests and gates have a limit of **16 physical lines** of code and configuration. Count test-only Rust items in `src/` and executable source or configuration in `tests/`, `scripts/`, `examples/`, `packaging/`, `.github/workflows/`, `.githooks/`, `assets/development/`, and `build.rs`. Count any other code that implements a test or gate in the same budget. Inputs, runtime assets, and historical reports are data for this count. Check both limits during review. Simplify or remove existing code before accepting a change that exceeds either limit.

The [native build workflow](../../.github/workflows/build.yml) gives each of three jobs 18 minutes, including checkout, toolchain acquisition, and compilation. The combined ceiling is **54 runner-minutes per pull request event**. The [native package smoke](first-release-testing.md) gives the operator **two minutes per host** from `up` through `stop`. Stop and record an overrun. Keep any owned-service cleanup after the deadline separate from the test result.
