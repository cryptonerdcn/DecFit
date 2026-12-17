# Getting started with DecFit

[All docs](../README.md) · [简体中文](getting-started_cn.md)

## Install the complete package

Download the complete package for your system from the [v0.1.0 release](https://github.com/cryptonerdcn/DecFit/releases/tag/v0.1.0). The automatic source archives do not include the native runtime. To [play the game or watch the replay](beat.md), you only need the game ZIP.

Use the [one-command installer](one-line-install.md) supplied with the release or download the archive for your platform. For a manual download, run the command below in the download directory. Compare the full digest with the value in the release notes. Stop if they differ.

| System | Verify version 0.1.0 |
| --- | --- |
| Apple Silicon | `shasum -a 256 decfit-0.1.0-macos-arm64.tar.gz` |
| Windows PowerShell | `Get-FileHash .\decfit-0.1.0-windows-x86_64.zip -Algorithm SHA256` |
| Linux x86-64 | `sha256sum decfit-0.1.0-linux-x86_64.tar.gz` |

The release source must be one you trust. A checksum verifies file contents. The packages have no publisher signature or Apple notarization. If the OS blocks a file, keep its protection settings and report the message.

By default, DecFit uses the current account with managed compatibility checks. Use [enhanced isolation](../reference/worker-isolation.md) with `--isolation require` to require OS restrictions. DecFit remembers the setting for that cache and port. An unsupported combination stops deployment.

## Run and select

If you used the one-command installation, open DecFit with the path the installer shows and go to step 3. Use that path for subsequent command examples.

1. Extract the whole package. Keep `runtimes/onnx` next to the executable. The executable is in `bin/` on Mac and Linux. Keep the other package files in their original positions, including the Windows root DLLs and `runtime-windows/`.
2. Open a terminal in the extracted directory. Run `./bin/decfit` on Mac/Linux or `.\decfit.exe` on Windows.
3. Use the highlighted task recommendation or select a model with the arrow keys. Press `Enter` for details or `3` for Deployment. On a READY deployment page, press `Enter` and wait for download, checks, startup, and a real task check.
4. Read the local address and actual device on Service. Press `a` to send the model's example and see the response. Press `Enter` or `Esc` to return to the connection details.

The decision example below uses Decima Base Clean INT8 on CPU. It supports Choice, Noul and Score on macOS arm64, Linux x86_64 and Windows x86_64. [Recorded three-platform checks](../evidence/decima-clean-cross-platform-2026-10-23.md)

Select other integrated entries by platform, device and available evidence. MiniLM FP32 provides reranking and ModernBERT provides classification. These tasks use their own APIs. The catalog shows the limits of research candidates.

The CLI prepares the fixed runtime. Users do not install Rust, compilers, Python, pip, uv, or Docker. Preparation shows phases and download progress. Esc cancels; Enter retries after failure. q keeps a successful background service, but cancels an active deployment before exit.

The default cache uses `decfit/v1` inside the OS user cache directory. Use the same cache for deployment and requests. Keep earlier development data in its original location.

## API and maintenance

The local API uses an automatically created private credential. Generated requests and CLI checks read it without manual setup. Use the same cache and port. See [local API access](../reference/local-api-security.md).

On the machine that runs the service, Mac/Linux users can run:

```sh
./bin/decfit --model decima-base-clean-int8-onnx-cpu request
./bin/decfit status
./bin/decfit stop
```

Generate a request file and edit it for your task. Check its fit before deployment. These commands use the same binding throughout.

```sh
./bin/decfit --model decima-base-clean-int8-onnx-cpu example --output request.json
./bin/decfit --model decima-base-clean-int8-onnx-cpu plan --request request.json
./bin/decfit --model decima-base-clean-int8-onnx-cpu --device cpu up
./bin/decfit --model decima-base-clean-int8-onnx-cpu request --file request.json
```

On Windows, replace `./bin/decfit` with `.\decfit.exe`. The example command writes UTF-8 to a new file without a running service. For an extraction binding, add `--task extract` to `example`. In the TUI, press `i` to import `request.json` and see the deployment plan. To compare bindings, generate an editable suite with `example --suite --output suite.json`, import it with `i`, and press `c`. See [task comparison](../models/task-comparison.md).

You can send a custom request through `--file` or `--stdin`. `api-example` prints curl and PowerShell commands for integration. The default address is `https://127.0.0.1:11436` on the service host. Another computer's localhost is a different address. The CLI creates a private local certificate automatically. Generated examples and current clients verify it without changing the system certificate store.

You can also use the CLI to deploy this binding, restart it offline and remove it.

```sh
./bin/decfit --model decima-base-clean-int8-onnx-cpu --device cpu up
./bin/decfit --model decima-base-clean-int8-onnx-cpu request
./bin/decfit stop
./bin/decfit --model decima-base-clean-int8-onnx-cpu --device cpu --offline up
./bin/decfit stop
./bin/decfit --model decima-base-clean-int8-onnx-cpu uninstall
```

Model removal deletes only the selected managed assets. It keeps other models and shared system tools. See CLI update and removal instructions for [Mac](../maintainers/mac-release-runbook.md), [Windows](../platforms/windows-local-install.md), and [Linux](../maintainers/linux-release-runbook.md). CLI installation and model caches are separate. Stop services you no longer need before removing the CLI.

## Offline upgrade and recovery

For an ONNX binding, use the complete CLI package and the fixed model files already in the local cache. Start with `decfit --model <id> --device cpu --offline up`. The CLI package supplies the ONNX Runtime files.

For an offline runtime upgrade, prepare a supplement on a connected machine with the same OS and architecture. Select the target binding and device, then run `decfit --model <id> --device <device> prepare-offline --output runtime-supplement`. Transfer that directory and run `decfit --model <id> --device <device> import-offline --input runtime-supplement` on the offline machine, then `decfit --model <id> --device <device> --offline up`. Model weights remain separate and must already be present. Import checks all fixed inputs before copying and does not stop or activate a service. See [runtime distribution](../maintainers/runtime-distribution-policy.md).

Use `repair --api-trust` for damaged API credentials or certificate identity. It preserves fixed model and runtime assets. If the current service record cannot prove ownership, select a fresh cache or port.

## If a step fails

- Run `doctor --json`. For an incompatible system, instruction set, disk budget, or package, select a suitable model or complete package.
- After download failure, keep the cache and retry the same model. Assets with verified fixed hashes can be reused.
- If the port is busy, select a free port with `--port`. Do not stop a foreign service.
- An API 503 can mean a busy service or a failed worker. Use bounded retries; if necessary, run `up` for the same model again.
- READY proves a functional route. General quality, calibration, and performance on other hosts remain `unknown`.

For feedback, provide the version, system/hardware, model, failed phase, and reproduction steps. Remove personal directories, prompts, images, host addresses, and secrets from logs. Do not upload the full cache.
