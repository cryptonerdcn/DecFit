# 重排序、分类和视觉 API

[文档目录](../README_cn.md) · [English](specialist-api.md)

所有接口要求自动生成的本地 Bearer 凭据。请使用运行服务的缓存和端口执行 `api-example`。参见[本地 API 访问和工作量限制](local-api-security_cn.md)。

两种专长任务共用本地服务生命周期。MiniLM FP32、MiniLM INT8 和 BGE 提供 `/v1/rerank`，ModernBERT FP32 提供 `/v1/classify`；它们不支持 `/v1/systemone`。`GET /v1/models` 的 `data[].capabilities` 给出任务、语言、接口、分数含义和限制。

排序请求包含可选 `model`、`query`、`documents` 字符串数组和可选 `top_n`。响应的 `results` 按相关性降序排列，包含原始文档 `index` 与 `relevance_score`。分数是选中图的原始相关性 logit，不是正确概率；同分时保留输入顺序。`top_n` 默认为全部候选。不同模型或精度的分数不能直接互比。

MiniLM INT8 使用独立 ID `minilm-l6-rerank-int8-onnx-cpu`，不替换 FP32。动态量化的批次与单配对结果可能不同；产品按最多 8 个配对的固定拆分运行，验收参考使用相同拆分。它不承诺与 FP32 数值一致。

分类请求包含可选 `model`、`text`、唯一类别描述 `labels`、可选 `multi_label` 和 `hypothesis_template`。模板默认 `This text is about {}.`，必须含一个 `{}` 占位符。文本作为 premise，模板填入类别后作为 hypothesis。标签对应 entailment=0、not_entailment=1。

- `multi_label=false`：对各类别的 entailment logit 做 softmax，分数总和为 1，用于互斥类别；一个候选时返回 1。
- `multi_label=true`：对每个类别的两个 NLI logit 分别做 softmax，返回 entailment 分数；分数之间不必总和为 1。

分类结果按分数降序排列，包含原始 `index`、`label`、`score`，并返回实际模式和模板。NLI 分数只说明当前文本/假设配对，不代表任意问题的 noul 或通用校准概率。

初版限制：1–32 个候选；每个文本配对最多 512 token；一请求最多 8192 个实际 token；不截断输入。每个字符串最多 65536 字节。批次最多 8 个配对，右侧 padding 和 attention mask 由受管适配生成。CPU session 使用 4 个计算线程；只用 CPU execution provider。等待 session 最多 1 秒，整次推理预算 30 秒；超时或运行时故障后服务降级，需 `up` 重启。无效 JSON 返回 400，参数/模型/任务不匹配返回 422，忙或运行时失效返回 503。健康页保持既有 200 + `degraded` 行为。

MiniLM 和 ModernBERT 当前面向英文。BGE `bge-reranker-v2-m3-onnx-cpu` 的固定模型为多语种，已完成本机中/日/英/混合文本的小型排序探针；这些案例不证明通用质量或校准。其他语言和硬件的结果为 unknown；各平台的验证范围见对应的支持矩阵。READY 表示功能路径验收，不代表质量排名或完整官方 SDK 兼容。

客户端遇到 503 时，应区分忙与运行时失效：忙时用有界退避重试；若 `/health` 为 degraded，应先通过 CLI `up` 恢复服务，避免持续重发。

## 单图候选选择

Decider Vision 使用 `/v1/vision/choice`，任务标识为 `vision_choice`。它只接受一张 PNG/JPEG 与文字，返回候选选择；不支持 System One、noul、score、视频或多图。`model` 可省略；`image` 包含 `mime_type` 和无 data-URL 前缀的标准 base64 `data`。不接受图片 URL、路径或其他字段。

```json
{
  "model": "decider-2b-vision-mps",
  "image": {"mime_type": "image/png", "data": "<base64>"},
  "text": "Look at the image and answer the question.",
  "question": "What color is the large rectangle?",
  "options": ["red", "blue", "green"]
}
```

响应包含 `model`、`choice`（原始 `index` 与 `option`）、按输入顺序排列的 `probabilities`（`index`、`option`、`probability`）、`score_type`、`image`（宽、高与实际视觉 token）和 `usage`（实际总输入 token，输出 token 为0）。分数是温度1的 letter-logit softmax，总和约为1；不是已校准的答案正确概率。相同分数按输入顺序选择。

限制：2–10个唯一非空候选；每个字符串最多65536字节，不接受模型保留 token。解码图片最多2MiB，边长32–1024，像素总数最多262144；仅单帧，格式须与MIME一致。按RGB像素读取，不自动旋转EXIF；processor保持固定上游归一化、BICUBIC缩放，最少65536/最多262144预处理像素。`Context:\n`加文字最多512 token，处理后的图像/文字/候选总输入最多1536 token。超限直接422，不截断。该路由JSON体最多4MiB，原有路由限制保持原样。

模型参数与读出logits必须在MPS，图像解码和processor在CPU；禁止CPU算子回退。模型为v5视觉权重，与v11文本路线分别管理。等待worker锁最多1秒，管道写入最多10秒，推理响应最多30秒；队列饱和返回503，超时或worker故障后health为200/degraded、推理503，需 `up` 恢复。格式错误/未知字段400，图片/参数/任务错误422；输入拒绝保留健康worker。`bench`使用独立的 `vision-color-choice-v1` 样本，不能与三问文本或ONNX配对负载混为同一计时任务。语言/一般质量仍为unknown，实际Mac支持由验收记录界定。

## 可复制接入和 503 重试（2026-10-05）

先用选中的模型启动服务，再生成匹配 endpoint 的请求：

```sh
decfit --model minilm-l6-rerank-onnx-cpu --device cpu up
decfit --model minilm-l6-rerank-onnx-cpu api-example
decfit --model modernbert-large-classify-onnx-cpu api-example --json
```

`api-example` 不启动或下载模型。普通输出用 quoted heredoc 防止 shell 展开 JSON。curl 对暂时故障（含 503）最多重试 3 次，间隔 1 秒，单次上限 180 秒，重试窗口 600 秒，并尊重 Retry-After；400/422 不重试。每次重试保持同一请求。curl 示例使用私有临时响应文件，退出时删除该文件，只输出最后一次响应。`--fail-with-body` 返回失败退出码并显示错误响应体；把 stdout 当作成功结果解析前，必须检查退出码。Windows PowerShell 示例把成功 JSON 对象写 stdout，通过 throw 把失败写 stderr；遇到 `diagnostic.retryable=false` 立即停止，否则保留相同的有界重试。两种传输都验证受管本地 HTTPS 证书，并使用固定 IPv4 loopback，关闭代理和重定向；curl 还禁用配置文件。复制请求时请保留这些控制。

503 表示忙、排队超时或 worker 故障。重试耗尽后检查 `/health` 和日志；故障 worker 不能靠无限重试恢复，应重新 `decfit up`。专长分数仍按各接口语义解释，不能当作已校准的决定概率。
