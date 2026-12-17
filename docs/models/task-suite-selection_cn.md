# 用自己的任务标签选择决定模型

[文档目录](../README_cn.md) · [English](task-suite-selection.md)

自动部署、切换和评测请使用[引导式任务比较](task-comparison_cn.md)。TUI 指定任务集后按 `c` 可启动该流程。下文手动命令仍然可用。

比较只针对同一主机上这份任务集及其标签，不构成通用模型排名，也不证明概率已经校准。

使用 schema version 1 的 JSON 任务集。运行 `decfit example --suite --output suite.json` 取得可编辑的格式示例。每条 case 需要唯一 `id`、`en`/`zh`/`ja` 等语言代码、标签理由 `rationale`、System One `request`，以及每个问题的 `expected` 答案。请求必须省略 `model`。Choice 标签必须对应选项；Noul 标签是布尔值；Score 标签是从零开始的等级序号。`rejections` 存放预期返回指定 4xx 状态的请求，也可以为空。

对每个待比较模型运行同一任务集：

```sh
decfit --model decima-base-clean-int8-onnx-cpu --device cpu up
decfit eval --suite my-tasks.json --output int8-results.json
decfit --model decima-base-clean-fp32-onnx-cpu --device cpu up
decfit eval --suite my-tasks.json --output fp32-results.json
decfit recommend --profile quality --suite my-tasks.json --json
```

部署仍会检查接入状态、硬件、固定资产和真实推理。两条 Decima binding 已在已有 Mac、Windows、Linux 主机通过原生 CPU 验收，见[三平台记录](../evidence/decima-clean-cross-platform-2026-10-23_cn.md)。其他模型也须按各自平台矩阵判断。协议检查失败时，评测仍保存用户指定的报告，命令返回错误，并删除该模型对应的旧评测缓存。

输出分别保留 Choice/Noul 的准确率和 Brier 分数，以及 Score 的归一化平均绝对误差。Brier 和误差越低越好；Brier 分数本身不证明校准。在至少两个有效本机结果中，只有一个模型在所有纳入指标上均不差、且至少一项更好时，Quality 才给出单一推荐。否则将存在指标取舍的模型保留在 `comparison_scope.shortlist` 中，不自行计算加权质量总分。没有测量的模型仍可见，并列入 `unmeasured_eligible`。

`--language chinese`、`english` 或 `japanese` 只使用对应语言的 case。`--language multilingual` 要求不止一种语言，并逐语言比较指标。任务集缺少所选语言时，不能据此给出质量赢家。结果只描述这些样本和标签，不证明标签正确、未参与训练，或能代表后续请求。

缓存必须匹配任务集的完整字节、当前 CLI 二进制、完整模型 manifest、设备、主机指纹、系统版本、CPU、RAM、运行时资产身份和 CPU 线程环境。样本数和指标范围也须与任务集一致。更换构建、主机、精度或修改任务集后，需要重新测量。通用质量、校准及未测量的内存仍为 `unknown`。卸载一个模型会删除它的评测缓存，并保留其他模型的记录。

在 TUI 中使用任务集：

```sh
decfit --device cpu tui --suite my-tasks.json
```

按 `r` 切换至 Quality。Browse 的 `SUITE` 标记实测候选清单；Detail 显示本地任务指标，或说明所选模型缺少当前结果。普通选择和部署仍可使用。`--suite` 不能与 mock snapshot 同时使用。

用户指定的评测报告包含原始输入和答案。推荐缓存位于选定的 DecFit 缓存目录，只保存来源身份和指标摘要，不复制原始 case 输入；两者均不会上传社区服务。速度选择仍独立处理：`bench` 测量固定请求，Fastest 需要当前本机可比较的计时。

文本请求支持 `model`、`state`、`questions`；问题支持 `type`、`instructions`、`criteria`，其中 `options` 是别名。未支持的字段会返回错误，尤其不会静默接受上游扩展 `long`、`ordinal` 或 `over`。各模型的输入上限和执行方式可从 `/v1/models` 查询。
