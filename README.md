<p align="center">
  <img src="docs/brand/decfit.svg" width="72" height="72" alt="">
</p>

<h1 align="center">DecFit</h1>

<p align="center"><strong>Find a decision model that fits your computer. Run it as a local API.</strong></p>

<p align="center">
  <a href="#get-decfit">Get DecFit</a> ·
  <a href="#local-api">Local API</a> ·
  <a href="#compare-models">Compare models</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="README_cn.md">简体中文</a>
</p>

DecFit is a command-line tool for local decision models. Your application can use these models to choose an action, rank search results or classify text with your own labels.

DecFit checks your devices, available memory and task requirements before you download a model. See which models you can deploy, then [compare speed and accuracy on your own data](#compare-models).

<p align="center">
  <a href="docs/guides/tui-spec.md"><img src="docs/brand/browse.svg" width="780" alt="DecFit terminal example. Coba is selected in the list of models available for deployment on an M4 Pro."></a>
</p>

## Get DecFit

Use the [one-command installer](docs/guides/one-line-install.md) or a complete **v0.1.0** archive. You need no compiler, Python environment or administrator access.

| Platform | Download | Run after extraction |
| --- | --- | --- |
| [macOS · Apple Silicon](docs/platforms/mac-support-matrix.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-macos-arm64.tar.gz) | `./bin/decfit` |
| [Windows · x64](docs/platforms/windows-support-matrix.md) | [ZIP](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-windows-x86_64.zip) | `.\decfit.exe` |
| [Linux · x86-64](docs/platforms/linux-support-matrix.md) | [tar.gz](https://github.com/cryptonerdcn/DecFit/releases/download/v0.1.0/decfit-0.1.0-linux-x86_64.tar.gz) | `./bin/decfit` |

[Check the SHA-256](docs/guides/getting-started.md) against the [release notes](https://github.com/cryptonerdcn/DecFit/releases/tag/v0.1.0). Extract all files into a private folder. The builds have no publisher signature or Apple notarization. Linux requires glibc 2.39 or later, AVX2 and FMA.

Start DecFit and select a `READY` model. Press **3** and then **Enter**. DecFit downloads and verifies the files, starts the service and runs inference. When the check passes, the terminal shows the local API address.

Press **a** to send a request, **s** to stop the service or **q** to leave it running. [Terminal guide](docs/guides/tui-spec.md)

<p align="center">
  <a href="#demo"><img src="demo/beat-preview.webp" width="336" alt="Coba hits all 65 notes on two drums through the DecFit local API."></a>
</p>

<p align="center">Left drum, right drum or wait? The game calls the DecFit local API to let Coba 150M choose.<br>
M4 Pro CPU · 65 of 65 notes hit · 40.9 ms median per request in this run · <a href="#demo">Try the demo</a></p>

## Local API

The default address is `https://127.0.0.1:11436`. The CLI handles authentication. Run `decfit api-example` for a curl or PowerShell example. If `decfit` is not on your `PATH`, use the executable path from the installation table.

After the first download, add `--offline` before `up` to restart the model from the cache.

| Task | Example models | Endpoint |
| --- | --- | --- |
| Choose an action, check a statement or score an item | Coba, Decima, Laya, Decider | `/v1/systemone` |
| Rank search results | MiniLM, BGE | `/v1/rerank` |
| Classify text with your own labels | ModernBERT | `/v1/classify` |
| Extract spans from text | Vela | `/v1/extract` |
| Choose an answer about one image | Decider Vision on Apple Silicon | `/v1/vision/choice` |

[Models and devices](docs/models/model-selection.md) · [API examples](docs/reference/specialist-api.md) · [Authentication](docs/reference/local-api-security.md)

## Compare models

Run `decfit example --suite --output suite.json` to create a sample file. Replace the examples with your inputs and expected answers. In the model browser, press **i** to import the file, then **c** to start the comparison.

DecFit runs eligible CPU models one at a time. Compare latency and accuracy, review the cases each model missed and select a model to deploy. [Comparison guide](docs/models/task-comparison.md) · [Local benchmarks](docs/models/benchmark-evidence.md)

## Demo

**DecFit Beat** is a 15-second rhythm game. [Download the ZIP](https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip), extract all files and open `index.html` in a browser. If you cloned the repository, open [demo/beat/index.html](demo/beat/index.html) on your computer.

- Select **Play**. Press **D** for red and **F** for blue, or tap the drums. Skip the bombs.
- Select **Coba replay** to watch the recorded run. The model received one text cue at a time. It had no access to the screen, music or future notes.

Both options work offline without DecFit. To test your CPU, run a new round with Coba.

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

</details>

[Game rules and setup](docs/guides/beat.md) · [Game source](demo/beat/)

---

[Documentation](docs/README.md) · [API access](docs/reference/local-api-security.md) · [Security](SECURITY.md) · [License](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
