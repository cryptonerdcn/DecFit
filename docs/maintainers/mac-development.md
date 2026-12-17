# Mac development environment

[All docs](../README.md) · [简体中文](mac-development_cn.md)

This process is for development and independent reference verification. Regular users still install the model through DecFit's precompiled CLI and managed runtime. The two sets of caches are separate, and the following commands do not operate the product cache.

[Decider Metal research](../evidence/decider-metal-p2c-2026-10-04.md) describes the hybrid timing and precision tests. Decider GGUF still runs on CPU.

The fixed development assets are in `.development-cache/`, which Git ignores and `cargo clean` does not remove. Current environments use CPython 3.12.16 / 20261026 / macOS arm64. The fixed source URL, archive size/hash and executable hash are in `assets/development/interpreter.json`. Current commands require uv 0.13.6; `--uv` selects its verified executable. Environments use `.development-cache/envs/3.12.16/<profile>/`, verify `assets/development/*.lock`, and install precompiled wheels. Older interpreters and reference environments remain available for historical checks.

The current locks apply `assets/development/security-constraints.in`. A new environment is a new reference version. It does not prove numerical equality with the older environment or change any historical measurements, artifact hashes or acceptance scope.

## Set up reference environments

Run the maintainer environment setup from the project root.

```bash
python3 scripts/bootstrap_mac_development.py --profile onnx --profile kev --profile sdk
python3 scripts/bootstrap_mac_development.py --profile decider
```

Model files have fixed URLs, sizes and hashes. Past Kev, Decider and Laya references used hashed upstream source archives at fixed commits. Keep model files, upstream sources and large binaries in the development cache.

## BGE and Laya reference checks

BGE original Torch, INT8, ORT CoreML provider and Laya independent Torch reference use `bge` maintainer environment; it contains fixed Torch, Transformers, ORT, ONNX and tokenizer dependencies, separate from the Rust ONNX path for ordinary users.

```bash
python3 scripts/bootstrap_mac_development.py --profile bge
```

The new fixed model assets include BGE original weight/community graph, MiniLM INT8, two Laya original Torch and Q8/F16 controls, as well as the old model assets used for final joint construction and acceptance. F16 is for research only and does not represent new bindings for the product. CPU/Metal performance studies are run sequentially to avoid mutual influence of GPU experiments. Successful and negative results of the study are recorded in corresponding evidence files; passing cannot be determined based solely on the interpreter, process, or port.
