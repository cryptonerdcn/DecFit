# Mac 维护者复现入口

[文档目录](../README_cn.md) · [English](mac-development.md)

本流程供开发与独立参考验证使用。普通用户仍通过 DecFit 的预编译 CLI 与受管运行时安装模型。两套缓存分开，以下命令不操作产品缓存。

[Decider Metal 数值研究](../evidence/decider-metal-p2c-2026-10-04_cn.md)记录了混合计算的速度和精度。Decider GGUF 仍使用 CPU。

固定开发资产位于 `.development-cache/`，Git 会忽略该目录，`cargo clean` 不删除它。当前环境使用 CPython 3.12.16 / 20261026 / macOS arm64；固定源 URL、档案大小/哈希和可执行文件哈希见 `assets/development/interpreter.json`。当前命令要求 uv 0.13.6，可用 `--uv` 选择已校验的程序。环境位于 `.development-cache/envs/3.12.16/<profile>/`，按 `assets/development/*.lock` 校验并安装预编译 wheel。旧解释器和参考环境保留，供核对历史。

当前锁文件应用 `assets/development/security-constraints.in`。新环境是新的参考版本；不能据此认定它与旧环境数值相同，也不能改写历史测量、资产哈希或验收范围。

## 重建与校验

在项目根目录准备维护者环境。

```bash
python3 scripts/bootstrap_mac_development.py --profile onnx --profile kev --profile sdk
python3 scripts/bootstrap_mac_development.py --profile decider
```

模型文件的 URL、大小和 SHA 固定。历史 Kev、Decider 和 Laya 参考使用带哈希的上游源码归档和固定提交。模型内容、上游源码与大型二进制保存在开发缓存中。

## 新增研究入口

BGE原始Torch、INT8、ORT CoreML provider及Laya独立Torch参考使用 `bge` 维护者环境；它含固定Torch、Transformers、ORT、ONNX和tokenizer依赖，与普通用户的Rust ONNX路径分开。

```bash
python3 scripts/bootstrap_mac_development.py --profile bge
```

新增固定模型资产包含BGE原始权重/社区图、MiniLM INT8、两Laya原始Torch与Q8/F16控制，以及最终共同构建验收使用的旧型号资产。F16仅为研究，不代表产品新增绑定。CPU/Metal性能研究依次运行，避免GPU实验相互影响。研究的成功与负面结果按对应证据文件记录；不能只根据解释器、进程或端口判定通过。
