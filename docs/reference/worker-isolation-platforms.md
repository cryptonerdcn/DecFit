# Worker isolation by platform

[All docs](../README.md) · [简体中文](worker-isolation-platforms_cn.md)

This document describes the explicit `--isolation require` mode and its qualification limits. Default `--isolation managed` uses the same fixed assets and adapters without these OS profiles. It retains independent integrity, private-state, authenticated API and owned-lifetime controls. Native inference acceptance is separate for both modes. See [protection modes](worker-isolation.md).

Worker isolation and native-runtime qualification are separate checks. A successful source build does not prove that an OS enforces a policy. The Linux and Windows implementations below are candidates. They remain **REVIEW** until native qualification passes. There is no unconfined retry.

The parent keeps installation, downloads, authentication and API handling. The inference launcher restricts the model worker before it executes Python or a model runtime. The trusted CLI, launcher, their startup dependencies, OS and drivers remain part of the trusted base. This is not isolation of every third-party component in the CLI.

## Linux candidate

The trusted launcher requires enabled [Landlock ABI 3 or newer](https://docs.kernel.org/userspace-api/landlock.html), a non-root user, equal real/effective IDs and no effective, permitted, inherited or ambient capabilities. It grants read access to the selected model/runtime and specific OS library/data paths. Only its new private scratch permits file writes. The initial executable and required ELF loader receive execute permission. Model and scratch roots do not receive execute permission.

The launcher sets `no_new_privs` and an architecture-checked seccomp filter before exec. The filter also rejects permission/owner/xattr/time changes, keyrings and shared/message IPC, because Landlock does not mediate all these operations. New syscalls at or above the unreviewed range fail with ENOSYS. Metadata such as stat results and symlink targets is not hidden. It rejects network sockets, connect/bind/listen, destination-address message calls, cross-process memory access, ptrace and io_uring. Only private Unix stream socket pairs are allowed. New processes are refused; thread creation is allowed. Existing stdin/stdout/stderr are explicit capabilities. Other inherited descriptors are close-on-exec.

Landlock has no API to query the current domain identity. The code therefore checks successful policy installation, observable kernel state and concrete access refusals. A private control file is readable before restriction and must be denied afterward. An overly broad input root that includes that control fails closed. Native tests must still prove the full boundary.

The candidate refuses native HTTP listener requests. A Landlock TCP port permission cannot restrict the bind address to loopback. It does not claim to support Julia's server route or GPU device access.

## Windows candidate

A new [per-user, per-app AppContainer profile](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createappcontainerprofile) has no network capabilities or loopback exemption. A trusted broker creates the worker suspended with the AppContainer identity, a child-process restriction, a one-process Job and only the three standard handles. It verifies the token and real file-access controls before resuming the worker. Closing the broker's last Job handle terminates the worker.

Selected assets receive temporary read/execute ACL entries. The new scratch receives write permission and a low integrity label. The AppContainer also has its own temporary OS-managed app-data and virtual registry state. This is not a claim that exactly one directory is writable or that no app state is created.

Original ACLs and opened no-follow object handles stay in parent memory. Cleanup does not trust a child-writable receipt. On normal parent-scope cleanup after the worker stops, it attempts to restore those ACLs and delete only this temporary profile. A killed parent or power loss can leave the added read/execute entries and profile; this is not crash-safe cleanup. Native tests must confirm token state, file/network/process refusals, ACL restoration, profile removal and cancellation behavior. The candidate refuses HTTP listeners and does not qualify CUDA or other GPU execution.

## Evidence limits

Recorded candidate checks include x86_64 Linux/MSVC source type checks with fixed Rust 1.88 target libraries in a private maintainer sysroot. These keep their original source/tool identities; they do not establish native acceptance of the current optimized build. Portable tests execute the actual argument-quoting and BPF-construction functions on the Mac with an explicit numeric-constant shim. These checks do not execute Landlock, seccomp or AppContainer on their native kernels. Explicit ignored native fixtures are provided; an ignored fixture is not a pass.

macOS policy and inference evidence are recorded separately. Linux/Windows qualification must use the matching CLI, runtime, host and policy. Older unconfined inference results do not qualify these new policies.

Sources: [Linux Landlock](https://docs.kernel.org/userspace-api/landlock.html), [Linux seccomp](https://docs.kernel.org/userspace-api/seccomp_filter.html), [Microsoft AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-for-legacy-applications-), [process attributes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute), [per-app profile creation](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createappcontainerprofile).
