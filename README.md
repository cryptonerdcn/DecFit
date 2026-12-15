<p align="center">
  <img src="docs/brand/decfit.svg" width="92" height="92" alt="">
</p>

<h1 align="center">DecFit</h1>

<p align="center"><strong>Find a decision model that fits your computer. Run it as a local API.</strong></p>

<p align="center">
  <a href="#get-decfit">Get DecFit</a> ·
  <a href="#try-a-decision">Try a decision</a> ·
  <a href="docs/task-comparison.md">Compare models</a> ·
  <a href="docs/local-api-security.md">API access</a> ·
  <a href="README_cn.md">简体中文</a>
</p>

Should a support ticket go to billing or shipping? Which search result best answers a question? DecFit runs small models on your own hardware and returns structured JSON your application can use.

<p align="center">
  <img src="docs/brand/browse.svg" width="780" alt="Model browser example on an Apple M4 Pro. Coba is selected. Julia, Decima and Vela also fit this sample host.">
</p>

- **Choose by task and hardware.** Check memory, disk space, devices and input limits before you download a model.
- **Deploy from the terminal.** DecFit verifies the downloads, sets up the runtime and runs real inference before it reports success.
- **Compare on your own data.** Give DecFit labeled cases and see where the models disagree. Measure speed on the computer that will run them.

## Get DecFit

Look for **v0.1.0** in [GitHub Releases](https://github.com/cryptonerdcn/DecFit/releases). Use the [one-command installer](docs/one-line-install.md) when the release lists it, or download the complete archive below. No Python, Rust, Docker or administrator access is required.

| Platform | Archive in the release | Run after extraction |
| --- | --- | --- |
| [macOS · Apple Silicon](docs/mac-support-matrix.md) | `decfit-0.1.0-macos-arm64.tar.gz` | `./bin/decfit` |
| [Windows · x64](docs/windows-support-matrix.md) | `decfit-0.1.0-windows-x86_64.zip` | `.\decfit.exe` |
| [Linux · x86-64](docs/linux-support-matrix.md) | `decfit-0.1.0-linux-x86_64.tar.gz` | `./bin/decfit` |

Check the [SHA-256](docs/getting-started.md) before you extract the archive. Keep the files together. These builds have no publisher signature or Apple notarization. Linux requires glibc 2.39 or later, AVX2 and FMA.

**In the terminal**, highlight a `READY` model, press `3` and then `Enter`. On the Service page, press `a` to send a sample request. Press `s` to stop the service or `q` to leave it running. [Keyboard guide](docs/tui-spec.md)

## Try a decision

Route a refund request with **Coba 150M**. This English example uses ONNX Runtime on the CPU. The first run downloads about 67 MB of model files. Run these commands in the extracted directory. On Windows, replace `./bin/decfit` with `.\decfit.exe`.

```sh
./bin/decfit --model coba-150m-ternary-onnx-cpu up
./bin/decfit --model coba-150m-ternary-onnx-cpu request
```

The built-in request asks the model to choose between `refund` and `other` for “A customer asks for a refund.” On an M4 Pro, the response included these fields. Your app can read `answers.intent.choice` to route the ticket.

```json
{"answers":{"intent":{"type":"choice","choice":"refund"}}}
```

### Try your own text

```sh
./bin/decfit --model coba-150m-ternary-onnx-cpu example --output ticket.json
# Edit ticket.json to try your own text and labels.
./bin/decfit --model coba-150m-ternary-onnx-cpu request --file ticket.json
./bin/decfit stop
```

The CLI handles authentication for `https://127.0.0.1:11436`. Run `api-example` in place of `request` to get a curl or PowerShell example. Once the files are cached, add `--offline` before `up` to restart without downloads.

## Pick a model with your own tickets

Run `./bin/decfit example --suite --output suite.json` to generate [six sample tickets](assets/examples/support-triage-suite.json). Replace them with your own cases and expected answers. Press `i` in the model browser to import the file, then `c` to compare. DecFit downloads and runs eligible CPU models one at a time. [Metrics and download scope](docs/task-comparison.md)

## What can you run?

| Task | Example models | Local endpoint |
| --- | --- | --- |
| Choose a label, check a statement or score an item | Coba, Decima, Laya, Decider | `/v1/systemone` |
| Rank search results | MiniLM, BGE | `/v1/rerank` |
| Classify text with your own labels | ModernBERT | `/v1/classify` |
| Extract spans from text | Vela | `/v1/extract` |
| Choose an answer about one image | Decider Vision on Apple Silicon | `/v1/vision/choice` |

Each model supports specific tasks and devices. `READY` means DecFit can deploy that configuration. Research entries show other candidates and their sources. Quality and speed stay `unknown` until you have matching evidence.

[Quick start](docs/getting-started.md) · [Task examples](docs/specialist-api.md) · [Local benchmarks](docs/benchmark-evidence.md) · [Security](SECURITY.md) · [License](LICENSE) · [Model and runtime licenses](THIRD_PARTY_NOTICES.md)
