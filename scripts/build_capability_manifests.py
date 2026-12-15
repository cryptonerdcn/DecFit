"""Build fixed stage-one manifests from audited Hub metadata and small files."""
import argparse
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REVISIONS = {
    "Mapika/decider-0.8b": "a0a01d6f8135298f400a8c856b355793012ae971",
    "mradermacher/decider-0.8b-GGUF": "001df41ddc126176cab96c8aec9ada45008fbe62",
    "Qwen/Qwen3.5-0.8B-Base": "dc7cdfe2ee4154fa7e30f5b51ca41bfa40174e68",
    "jaredpalmer/kev-0.8b": "9a45d25eb2ab761841196625383fa1dff0e56c1e",
    "Mapika/decider-4b-GGUF": "b79f09d9ba7837f1b744295ea267b55d08e958ec",
    "Qwen/Qwen3.5-4B-Base": "1001bb4d826a52d1f399e183466143f4da7b741b",
    "jaredpalmer/kev-4b": "6cfce5c2fa4b4bd64026336ab649c5ca78857d52",
}


def assets(root, repo, names, prefix=""):
    directory = root / repo / REVISIONS[repo]
    if not (directory / "metadata.json").exists():
        directory = root / repo
    metadata = json.loads((directory / "metadata.json").read_text())
    if metadata["sha"] != REVISIONS[repo]:
        raise ValueError("metadata revision differs from the approved audit")
    selected = []
    for name in names:
        asset = next(a for a in metadata["siblings"] if a["rfilename"] == name)
        sha = asset.get("lfs", {}).get("sha256")
        if not sha:
            sha = hashlib.sha256((directory / name).read_bytes()).hexdigest()
        kind = "gguf" if name.endswith(".gguf") else "safetensors" if name.endswith(".safetensors") else "json" if name.endswith(".json") else "weights" if name.endswith(".pt") else "text"
        selected.append(dict(name=prefix + name, size=asset["size"], sha256=sha, kind=kind,
                             url=f"https://huggingface.co/{repo}/resolve/{REVISIONS[repo]}/{name}?download=true"))
    return selected


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path("/private/tmp/decfit-capability-implementation"))
    selected = parser.add_mutually_exclusive_group()
    selected.add_argument("--decider-4b-root", type=Path, help="Build only the fixed Decider 4B manifest")
    selected.add_argument("--kev-4b-root", type=Path, help="Build only the fixed Kev 4B manifest")
    args = parser.parse_args()
    def manifest(model_id, repo, selected, filename):
        destination = ROOT / "assets/models" / filename
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(json.dumps(dict(id=model_id, repo=repo, revision=REVISIONS[repo], assets=selected), indent=2) + "\n")
    if args.decider_4b_root:
        manifest("decider-4b-v2.1-gguf-q4-cpu", "Mapika/decider-4b-GGUF",
                 assets(args.decider_4b_root, "Mapika/decider-4b-GGUF", ["decider-4b-v2.1-Q4_K_M.gguf", "tokenizer.json", "tokenizer_config.json", "decider_config.json", "chat_template.jinja", "README.md"]), "decider-4b.json")
        return
    if args.kev_4b_root:
        manifest("kev-4b-mlx", "jaredpalmer/kev-4b",
                 assets(args.kev_4b_root, "Qwen/Qwen3.5-4B-Base", ["model.safetensors-00001-of-00002.safetensors", "model.safetensors-00002-of-00002.safetensors", "model.safetensors.index.json", "config.json", "tokenizer.json", "tokenizer_config.json", "vocab.json", "merges.txt", "LICENSE"], "base/") +
                 assets(args.kev_4b_root, "jaredpalmer/kev-4b", ["adapter_config.json", "adapter_model.safetensors", "head.pt", "README.md"], "checkpoint/"), "kev-4b.json")
        return
    manifest("decider-0.8b-gguf-q8-cpu", "Mapika/decider-0.8b",
             assets(args.root, "mradermacher/decider-0.8b-GGUF", ["decider-0.8b.Q8_0.gguf"]) +
             assets(args.root, "Mapika/decider-0.8b", ["tokenizer.json", "tokenizer_config.json", "decider_config.json", "config.json", "chat_template.jinja"]), "decider-0.8b.json")
    manifest("kev-0.8b-mlx", "jaredpalmer/kev-0.8b",
             assets(args.root, "Qwen/Qwen3.5-0.8B-Base", ["model.safetensors-00001-of-00001.safetensors", "model.safetensors.index.json", "config.json", "tokenizer.json", "tokenizer_config.json", "vocab.json", "merges.txt"], "base/") +
             assets(args.root, "jaredpalmer/kev-0.8b", ["adapter_config.json", "adapter_model.safetensors", "head.pt"], "checkpoint/"), "kev-0.8b.json")


if __name__ == "__main__":
    main()
