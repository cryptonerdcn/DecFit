# DecFit Beat

[All docs](../README.md) · [简体中文](beat_cn.md)

## Play offline

1. [Download the game ZIP](https://raw.githubusercontent.com/cryptonerdcn/DecFit/main/demo/DecFit-Beat.zip) and extract all the files. In a checkout, use [demo/beat](../../demo/beat/) instead.
2. Open `index.html` in a recent browser. Keep the tab in view. You need no server or model to play.
3. Select **Play**. When a note reaches a drum, press **D** or **←** for red and **F** or **→** for blue. You can also tap the left or right drum. Do nothing for a bomb. Press **Esc** to stop.

The track lasts 15 seconds at 128 BPM. Hit all 65 notes and avoid 4 bombs. A hit within 35 ms of the beat is **Perfect**. Up to 73 ms early or late is **Great**. A miss, an extra hit or a bomb ends the combo.

## Let Coba play on your CPU

[Install DecFit v0.1.0](getting-started.md) from the complete package. Open a terminal in the game folder that contains `index.html`. Set the executable path in the first line. Keep the DecFit package files together. On the first run, DecFit downloads about 67 MB of model files.

Run the commands one at a time. Wait for `up` to succeed before you run the game script. If the same Coba service is already active, skip `up` and `stop`.

### macOS or Linux

The script uses Perl with the standard modules JSON::PP and Time::HiRes. This example uses the default [installer](one-line-install.md) path. For a manual installation, set `dfbin` to the full path to `bin/decfit` in the extracted package.

```sh
dfbin="$HOME/.local/decfit/bin/decfit"
"$dfbin" --model coba-150m-ternary-onnx-cpu --device cpu up
perl play.pl "$dfbin"
"$dfbin" stop
```

### Windows

Use Windows PowerShell 5.1 where your policy permits scripts. Use the `decfit.exe` inside the [complete Windows package](../platforms/windows-local-install.md). Extract it to a folder only you can write to. Adjust the path if your ZIP tool adds another folder.

```powershell
$dfbin = "$HOME\Downloads\decfit-0.1.0-windows-x86_64\decfit.exe"
& $dfbin --model coba-150m-ternary-onnx-cpu --device cpu up
.\play.ps1 -DecFit $dfbin
& $dfbin stop
```

### See your score

Select **Load run** in the game. Open the new `beat-*.json` in the terminal's working directory. The game replays the actions and calculates the score. The file contains the model ID, request count, actions and timings. It omits waits on an empty lane. The browser sends no requests to DecFit and receives no API credentials.

If port 11436 is busy, add `--port 11437` before both `up` and `stop`. Use `perl play.pl "$dfbin" 11437` or `.\play.ps1 -DecFit $dfbin -Port 11437`. After the initial download, you can add `--offline` before `up`. See [diagnostics](diagnostics.md) for startup errors.

## What the score measures

The scripts read the same [chart and question](../../demo/beat/chart.js) as the game. After one warm-up request, each script sends one text cue at a time through `decfit request --stdin` to the local `/v1/systemone` endpoint. The model sees only `Red note`, `Blue note`, `Bomb` or `Empty` and the three choices. It has no access to the audio, video or future notes.

| Cue | Expected action |
| --- | --- |
| Red note | `left` |
| Blue note | `right` |
| Bomb or empty lane | `wait` |

A cue is visible from 64 ms before the beat to 48 ms after it. The script applies the answer when it arrives. The clock continues while the script waits. Slow replies can miss a note or skip the next cue. Each request includes CLI startup time. The scripts poll for 14 seconds and the track ends at 15 seconds.

**Coba replay** uses the [recorded actions](../../demo/beat/replay.js) from one run on an Apple M4 Pro with DecFit 0.1.0, Coba 150M ternary and ONNX Runtime on CPU. That run sent 344 requests directly over local HTTPS. Median request time was 40.9 ms. Coba hit 65 notes and avoided all 4 bombs. The 67 MB figure is the model download size. This result applies only to this setup and chart. For your own task, [compare models with labeled examples](../models/task-comparison.md).
