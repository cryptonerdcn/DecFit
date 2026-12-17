<p align="center">
  <img src="docs/brand/decfit.svg" width="72" height="72" alt="">
</p>

<h1 align="center">DecFit</h1>

<p align="center"><strong>Find a decision model that fits your computer. Run it as a local API.</strong></p>

<p align="center">
  <a href="#get-decfit">Get DecFit</a> ·
  <a href="https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip">Download the game</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="README_cn.md">简体中文</a>
</p>

<p align="center">
  <a href="docs/guides/beat.md"><img src="demo/beat-preview.webp" width="416" alt="DecFit Beat. Coba plays the red and blue drums and skips bombs at 128 BPM."></a>
</p>

<p align="center"><strong>65 notes. 4 bombs. No misses.</strong><br>
Coba 150M on an Apple M4 Pro CPU · 40.9 ms median per local API request</p>

## Play DecFit Beat

[Download the ZIP](https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip), extract all files and open `index.html` in a browser. The game runs offline. You can also open [demo/beat/index.html](demo/beat/index.html) from a local checkout.

- **Play** a 15-second round. Press **D** for red and **F** for blue, or tap the drums. Skip the bombs.
- **Coba replay** shows the run above. The game sent one text cue at a time to DecFit. Coba chose `left`, `right` or `wait`. It had no access to the screen, music or future notes.
- **Load run** lets you see how Coba did on your CPU. Run the commands below first.

<details>
<summary><strong>Run Coba on your computer</strong></summary>

[Get DecFit](#get-decfit). Open a terminal in the game folder next to `index.html`. Set the path to your DecFit executable. The first run downloads about 67 MB of model files. If Coba is already running, skip `up` and `stop`.

**macOS or Linux** with Perl and the default DecFit installation

```sh
dfbin="$HOME/.local/decfit/bin/decfit"
"$dfbin" --model coba-150m-ternary-onnx-cpu --device cpu up
perl play.pl "$dfbin"
"$dfbin" stop
```

**Windows PowerShell 5.1** with the complete DecFit ZIP extracted under Downloads

```powershell
$dfbin = "$HOME\Downloads\decfit-0.1.0-windows-x86_64\decfit.exe"
& $dfbin --model coba-150m-ternary-onnx-cpu --device cpu up
.\play.ps1 -DecFit $dfbin
& $dfbin stop
```

Select **Load run** and open the new `beat-*.json`. Each hit counts when the reply arrives. The scripts start the CLI for each request. That time counts, so the score can differ from the original direct API run.

[Game rules and setup](docs/guides/beat.md) · [Game source](demo/beat/)

</details>

## Get DecFit

DecFit checks your hardware before you download a model. You can [compare speed and accuracy on your own examples](docs/models/task-comparison.md), then deploy the model you choose. DecFit checks the files, starts the runtime and runs inference before it reports success.

Use the [one-command installer](docs/guides/one-line-install.md) or a complete **v0.1.0** archive. You need no compiler, Python environment or administrator access.

| Platform | Download | Run after extraction |
| --- | --- | --- |
| [macOS · Apple Silicon](docs/platforms/mac-support-matrix.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-macos-arm64.tar.gz) | `./bin/decfit` |
| [Windows · x64](docs/platforms/windows-support-matrix.md) | [ZIP](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-windows-x86_64.zip) | `.\decfit.exe` |
| [Linux · x86-64](docs/platforms/linux-support-matrix.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-linux-x86_64.tar.gz) | `./bin/decfit` |

[Check the SHA-256](docs/guides/getting-started.md) against the [release notes](https://github.com/cryptonerdcn/DecFit/releases/tag/v0.1.0). Extract all files into a private folder. The builds have no publisher signature or Apple notarization. Linux requires glibc 2.39 or later, AVX2 and FMA.

Select a `READY` model. Press **3** and then **Enter** to deploy it. Press **a** to send a request, **s** to stop the service or **q** to leave it running. [Terminal guide](docs/guides/tui-spec.md)

## Local API

The CLI handles authentication for `https://127.0.0.1:11436`. Run `decfit api-example` for a curl or PowerShell example. After the first download, use `--offline` before `up` to reuse cached files.

| Task | Example models | Endpoint |
| --- | --- | --- |
| Choose an action, check a statement or score an item | Coba, Decima, Laya, Decider | `/v1/systemone` |
| Rank search results | MiniLM, BGE | `/v1/rerank` |
| Classify text with your own labels | ModernBERT | `/v1/classify` |
| Extract spans from text | Vela | `/v1/extract` |
| Choose an answer about one image | Decider Vision on Apple Silicon | `/v1/vision/choice` |

[Model support](docs/models/model-selection.md) depends on the task and device. Only `READY` configurations can deploy. A game score applies to that chart and run. Use [local measurements](docs/models/benchmark-evidence.md) for your workload.

[Documentation](docs/README.md) · [API access](docs/reference/local-api-security.md) · [Security](SECURITY.md) · [License](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
