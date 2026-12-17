# Security policy

[Chinese](SECURITY_cn.md)

DecFit installs model data and runs native libraries or fixed worker code with the current user's authority. We review these inputs as executable or parser inputs. A fixed version, matching SHA-256, functional test, or model score is not proof that an input has no vulnerability or malicious behavior.

## Report a vulnerability privately

If this repository has GitHub private vulnerability reporting enabled, use [Report a vulnerability](https://github.com/cryptonerdcn/DecFit/security/advisories/new). The repository must show that option and accept the report; this document does not establish that the account setting is enabled. Its availability has not been verified from this checkout.

If that option is unavailable, open a public issue only to request a private reporting channel. Do not put credentials, personal inputs, raw model/cache files, host addresses, or a working exploit in that issue. No private email address or alternate contact has been designated here. Do not send secrets to an unverified account or channel.

In a private report, include the exact CLI/source or package hash, model/runtime identity, OS and architecture, affected phase, preconditions, and the smallest safe reproduction. Separate actual observations from hypotheses. Remove unrelated user data. Do not test other users' services or systems without permission.

## Supported security scope

Security work applies to the latest reviewed source and its specifically verified packages. Older local preview candidates and existing running services do not gain a fix when this repository changes. The version string alone does not identify every preview build: use the source/package hashes and platform evidence. Update or rebuild through the project's maintainer release flow, restart the service, and recheck affected routes.

The 0.1.0 packages have no publisher signature or Apple notarization. Check the release notes for the exact systems and files tested. Clean-system tests, publisher verification and public downloads each have a separate scope.

## Security boundaries

- The default API uses HTTPS on IPv4 loopback, with a private managed certificate, automatic owner credentials, server identity proofs and instance session keys. It is not a shared multi-user network service. See [local API access](docs/reference/local-api-security.md).
- Workers and native libraries are trusted execution inputs. Environment filtering and offline flags do not create an OS security sandbox. Code already running as the same OS user can have comparable access to files and processes.
- Treat model output as untrusted data. A decision or score alone must not authorize a command, file operation, or access grant. Functional availability and upstream parity do not establish calibration, resistance to adversarial inputs, or absence of a model backdoor.
- Benchmark/evaluation records and runtime logs can contain private input or output. Keep raw records private and share only reviewed summaries. See [security controls and limits](docs/reference/security.md).

Known dependency versions are checked separately from exploit reachability. Continuing advisory and secret checks are engineering controls, not a guarantee of no unknown vulnerability. Do not interpret an incomplete or failed check as a clean result.
