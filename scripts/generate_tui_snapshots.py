#!/usr/bin/env python3
"""Generate the review snapshots from DecFit's actual TUI renderer."""

import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "docs" / "tui"


def cases():
    for model in ("coba-150m-ternary-onnx-cpu", "decision-2.0-kai-0.6b-gguf-q8-cpu"):
        yield f"detail-{model}-80x24.txt", [
            "tui", "--snapshot", "detail", "--select", model, "--compact",
        ]
    for model in ("decima-base-clean-int8-onnx-cpu", "decima-base-clean-fp32-onnx-cpu"):
        for screen in ("detail", "deployment"):
            for compact,suffix in ((False,""),(True,"-80x24")):
                args=["tui","--snapshot",screen,"--select",model]
                if compact: args.append("--compact")
                yield f"{screen}-{model}{suffix}.txt",args
    for model in ("julia-1-gguf-q8-cpu","vela-2.0-onnx-cpu","gliner2.5-multi-decide-torch-cpu",
                  "cj-medical-torch-cpu","frida-decisions-int8-onnx-cpu","arc-decide-0.4b-onnx-cpu",
                  "clef-text-0.6b-coreml","intern-decision-0.8b-coreml","h2o-lightning-4b-gguf-q4-cpu"):
        yield f"detail-{model}-80x24.txt",["tui","--snapshot","detail","--select",model,"--compact"]
    for model in ("julia-1-gguf-q8-cpu","vela-2.0-onnx-cpu"):
        yield f"deployment-{model}-80x24.txt",["tui","--snapshot","deployment","--select",model,"--compact"]
    for host in ("mac","windows","linux"):
        for screen in ("browse","detail","service"):
            args=["tui","--snapshot-host",host,"--snapshot",screen,"--select","vela-2.0-onnx-cpu","--task","extract","--compact"]
            if screen=="service": args.append("--sample-running")
            yield f"{host}-{screen}-extract-80x24.txt",args
    for screen in ("browse", "detail", "deployment", "service", "help"):
        for compact, suffix in ((False, ""), (True, "-80x24")):
            args = ["tui", "--snapshot-host", "linux", "--snapshot", screen, "--select", "minilm-l6-rerank-onnx-cpu"]
            if compact:
                args.append("--compact")
            if screen == "service":
                args.append("--sample-running")
            yield f"linux-{screen}{suffix}.txt", args
    for model in ("kev-0.8b-torch-fp32-cpu", "von-1.2-torch-fp32-cpu", "laya-multilingual", "decider-2b-v11-gguf-q4-cpu", "bge-reranker-v2-m3-onnx-cpu", "kev-4b-torch-fp32-cpu", "decider-2b-vision-torch-fp32-cpu"):
        for screen in ("detail", "deployment"):
            yield f"linux-{screen}-{model}-80x24.txt", ["tui", "--snapshot-host", "linux", "--snapshot", screen, "--select", model, "--compact"]
    for model in ("kev-0.8b-torch-fp32-cpu", "von-1.2-torch-fp32-cpu"):
        yield f"linux-service-{model}-80x24.txt", ["tui", "--snapshot-host", "linux", "--snapshot", "service", "--select", model, "--sample-running", "--compact"]
    for screen in ("browse", "detail", "deployment", "service", "help"):
        for compact, suffix in ((False, ""), (True, "-80x24")):
            args = ["tui", "--snapshot-host", "windows", "--snapshot", screen]
            if compact:
                args.append("--compact")
            if screen == "service":
                args.append("--sample-running")
            yield f"windows-{screen}{suffix}.txt", args
    for compact, suffix in ((False, ""), (True, "-80x24")):
        for label, args in (
            ("browse-choice-score", ["--snapshot", "browse", "--decision-type", "choice", "--decision-type", "score"]),
            ("detail-unknown-contract", ["--snapshot", "detail", "--select", "semif-4b-mlx"]),
            ("detail-vision-language-unknown", ["--snapshot", "detail", "--select", "decider-2b-vision-mps", "--task", "vision", "--language", "english"]),
        ):
            yield f"{label}{suffix}.txt", ["tui", *args, *(["--compact"] if compact else [])]

    for screen in ("detail", "deployment", "service"):
        for compact, suffix in ((False, ""), (True, "-80x24")):
            args = ["tui", "--snapshot-host", "windows", "--snapshot", screen,
                    "--select", "gutsy-0.8b-v04-gguf-q8-cpu"]
            if compact:
                args.append("--compact")
            if screen == "service":
                args.append("--sample-running")
            yield f"windows-{screen}-gutsy{suffix}.txt", args

    for sample in ("downloading", "failed", "cancelled"):
        yield f"windows-deployment-{sample}-80x24.txt", [
            "tui", "--snapshot-host", "windows", "--snapshot", "deployment",
            "--sample-deployment", sample, "--compact",
        ]
    for model in ("laya-multilingual", "bge-reranker-v2-m3-onnx-cpu", "kev-0.8b-cuda",
                  "decider-0.8b-gguf-q4-cpu", "decider-2b-v11-gguf-q8-cpu", "decider-4b-v2.1-gguf-q8-cpu"):
        yield f"windows-detail-{model}-80x24.txt", [
            "tui", "--snapshot-host", "windows", "--snapshot", "detail",
            "--select", model, "--compact",
        ]
    for profile,task,language,label in (("balanced","rerank","chinese","rerank-zh"),
          ("balanced","classify","english","classify-en"),("quality","decision","any","quality-unknown"),
          ("fastest","rerank","english","fastest-unmeasured")):
        for compact,suffix in ((False,""),(True,"-80x24")):
            args=["tui","--snapshot","browse","--profile",profile,"--task",task,"--language",language]
            if compact: args.append("--compact")
            yield f"browse-{label}{suffix}.txt",args

    for sample in ("downloading", "failed", "cancelled"):
        for compact, suffix in ((False, ""), (True, "-80x24")):
            args = ["tui", "--snapshot", "deployment", "--sample-deployment", sample]
            if compact:
                args.append("--compact")
            yield f"deployment-{sample}{suffix}.txt", args
    for screen in ("browse", "detail", "deployment", "service", "help"):
        for compact, suffix in ((False, ""), (True, "-80x24")):
            args = ["tui", "--snapshot", screen]
            if compact:
                args.append("--compact")
            yield f"{screen}{suffix}.txt", args
    for screen, filename, compact in (
        ("detail", "detail-candidate.txt", False),
        ("deployment", "deployment-blocked.txt", False),
        ("deployment", "deployment-blocked-80x24.txt", True),
    ):
        args = ["tui", "--snapshot", screen, "--select", "decider-2b-mps"]
        if compact:
            args.append("--compact")
        yield filename, args
    for screen, filename in (
        ("detail", "detail-coreml-ane-80x24.txt"),
        ("deployment", "deployment-coreml-ane-blocked-80x24.txt"),
    ):
        args = [
            "tui", "--snapshot", screen, "--select",
            "laya-multilingual-coreml-ane-fp16", "--compact",
        ]
        yield filename, args
    for screen, filename in (
        ("detail", "detail-coreml-ready-80x24.txt"),
        ("deployment", "deployment-coreml-ready-80x24.txt"),
    ):
        args = [
            "tui", "--snapshot", screen, "--select",
            "laya-multilingual-coreml", "--compact",
        ]
        yield filename, args
    for model, label in (
        ("decider-2b-v11-gguf-q4-cpu", "decider-cpu"),
        ("von-1.2-mps", "von-mps"),
        ("decider-0.8b-gguf-q8-cpu", "decider-small"),
        ("decider-4b-v2.1-gguf-q4-cpu", "decider-4b"),
        ("kev-0.8b-mlx", "kev-mlx"),
        ("kev-4b-mlx", "kev-4b-mlx"),
        ("decider-2b-vision-mps", "vision-mps"),
        ("minilm-l6-rerank-onnx-cpu", "minilm-onnx"),
        ("minilm-l6-rerank-int8-onnx-cpu", "minilm-int8-onnx"),
        ("bge-reranker-v2-m3-onnx-cpu", "bge-onnx"),
        ("modernbert-large-classify-onnx-cpu", "modernbert-onnx"),
    ):
        for screen in ("detail", "deployment"):
            yield f"{screen}-{label}-80x24.txt", [
                "tui", "--snapshot", screen, "--select", model, "--compact",
            ]
    for model,label in (("decider-2b-vision-mps","vision"),("minilm-l6-rerank-onnx-cpu","minilm"),("minilm-l6-rerank-int8-onnx-cpu","minilm-int8"),("modernbert-large-classify-onnx-cpu","modernbert"),("bge-reranker-v2-m3-onnx-cpu","bge")):
        for compact,suffix in ((False,""),(True,"-80x24")):
            args=["tui","--snapshot","service","--sample-running","--select",model]
            if compact: args.append("--compact")
            yield f"service-{label}{suffix}.txt",args
    for compact, filename in ((False, "service-running.txt"), (True, "service-running-80x24.txt")):
        args = ["tui", "--snapshot", "service", "--sample-running"]
        if compact:
            args.append("--compact")
        yield filename, args
    yield "service-response-80x24.txt", [
        "tui", "--snapshot", "service", "--compact", "--sample-running", "--sample-response",
    ]
    yield "mac-service-extract-response-80x24.txt", [
        "tui", "--snapshot", "service", "--compact", "--sample-running", "--sample-response",
        "--task", "extract", "--select", "vela-2.0-onnx-cpu",
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target" / "debug" / "decfit")
    options = parser.parse_args()
    binary = options.bin.resolve()
    if not binary.is_file():
        parser.error(f"binary not found: {binary}")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    count = 0
    # Snapshot runs must not read or change a user's saved service mode.
    with TemporaryDirectory(prefix="decfit-tui-snapshots-") as cache:
        for filename, args in cases():
            rendered = subprocess.check_output([str(binary), "--cache-dir", cache, *args], text=True, encoding="utf-8")
            path = OUTPUT / filename
            path.write_text(rendered, encoding="utf-8")
            count += 1
    print(f"Generated {count} TUI snapshots")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
