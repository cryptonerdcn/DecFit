# Windows development and use

[All docs](../README.md) · [简体中文](windows-development_cn.md)

Extract the complete ZIP. Keep `decfit.exe`, adjacent DLLs, and `runtime-windows/`. Run `.\decfit.exe` in that directory. Select a READY entry with arrow keys or j/k. Enter opens Detail, then Deployment; Enter again deploys automatically. CPU is the default. d selects CUDA for accepted Laya and Decider Q8 entries. Decider Q4 stays on CPU. Esc cancels; Enter retries a failure. q cancels deployment before exit, but keeps a successful service. See the [support matrix](../platforms/windows-support-matrix.md).

The generated request uses the selected model task and its managed HTTPS certificate:

```powershell
.\decfit.exe doctor --json
.\decfit.exe recommend --json
.\decfit.exe --model laya-typed-decisions --device cpu up
.\decfit.exe --model laya-typed-decisions api-example
# Run the generated HTTPS request after you review its fixed test input.
.\decfit.exe bench --iterations 20
.\decfit.exe stop
.\decfit.exe --model laya-typed-decisions --offline up
.\decfit.exe --model laya-typed-decisions uninstall
```

One cache manages one service. The default listener is local. Removal deletes only the selected managed assets and keeps shared llama.cpp. Stop verifies the actual image, creation time, and command arguments. Process Jobs clean children after cancellation/failure. Damaged DLLs are repaired into a new generation from verified archives, without replacing loaded files. External Windows llama.cpp must also match the complete fixed identity.

Decider names keep the existing `-cpu` suffix. Q8 entries can still explicitly select CUDA: `decfit --model decider-2b-v11-gguf-q8-cpu --device cuda up`. Q4 CUDA experiments remain visible, but failed numeric gates prevent one-step use.

On Windows, `api-example` prints executable PowerShell 5.1/7 UTF-8 requests. It supports at most three temporary-error retries and Retry-After. Wide Service examples and CLI quick requests share the formatter; compact pages provide the command. PowerShell may redirect `up` output. After the command ends, the background service keeps its own log handles.

These are maintainer commands. Caches stay in project `.development-cache`; global PATH is unchanged:

```powershell
.\scripts\bootstrap_windows_development.ps1
.\scripts\windows_cargo.ps1 build --release --offline --bin decfit
.\scripts\package_windows.ps1 -Executable .\target\release\decfit.exe `
  -OnnxRuntimePackage 'C:\path\to\microsoft.ml.onnxruntime.1.32.0.nupkg'
```

Before packaging, place the seven matching DLLs from `assets/windows/vcruntime-manifest.json` in adjacent `runtime-windows/`. Their source is the fixed VC Redist allowed for redistribution. Scripts check sizes/hashes without installing system components. A Cargo binary without the complete bundle is REVIEW.

Complete packages check all seven fixed CRT files in both the CLI root and `runtime-windows`, plus the actual loaded module source. System libraries cannot substitute for package acceptance. Missing or replaced root DLLs stop deployment before model downloads. Maintainer Cargo outputs also need the full root layout and bundle.

Quote paths with spaces or Chinese characters in PowerShell.

```powershell
& '.\完整包\decfit.exe' doctor --json
```

Windows can lock a running exe. Use another `--target-dir` for a build or stop the corresponding service first. Formal publication still needs a clean host, minimum system tests, signing, a real download entry point, and license checks.
