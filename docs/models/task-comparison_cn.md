# 用本地任务标签比较模型

[文档目录](../README_cn.md) · [English](task-comparison.md)

这些命令属于当前开发源码。请使用匹配的完整 DecFit 包，包内必须包含所需的固定运行时。macOS、Windows 和 Linux 已接入的 CPU 绑定使用相同命令；各平台支持的绑定和设备可能不同。

比较结果只适用于本次输入、程序、主机、设备、模型和运行时文件。结果不能证明通用质量或概率已经校准。

完整安装包可离线生成一份可编辑的比较套件。套件用六个虚构客服案例展示 Choice、Noul 和 Score 的字段与标签。部署选型时，请换成自己的案例和标签。

```sh
decfit example --suite --output suite.json
decfit compare --suite suite.json --output-dir comparison-001 --json
```

命令先检查任务、语言、设备和主机条件。每个模型运行前，还会检查当前部署计划和可用内存估计。随后自动下载或复用固定资产，依次启动模型，逐例确认输入没有被截断，评测标签，最后停止本次比较服务。比较使用独立缓存和本地端口，主缓存的服务可继续响应。输出目录和主缓存必须分开，路径别名和父子目录也不能重合。任务记录保留研究候选，但不会安装它们。

不指定 `--models` 时，命令按现有内存规则和下载量选择两个最小的可用 CPU 绑定。CLI 默认使用 CPU；全局 `--device` 会应用于全部选中绑定。输入完整性检查失败或结果未知时，该模型不能进入评测。失败和被拦截的模型仍保留在结果中，命令返回失败退出码。

在已打开的 TUI 上，从 Browse 或 Detail 按 `i`，输入带标签 JSON 任务集的路径。在 Browse 按 `c` 开始 CPU 比较。比较完成后，选择一条已完成的结果，按 `Enter` 打开该模型的 CPU 部署页。再次按 `Enter` 才启动服务。也可继续用 `decfit tui --suite <suite.json>` 在启动时指定任务集。

`Esc` 取消比较。`q` 先取消再退出。在同一 TUI 会话再次按 `c` 可以恢复未完成的任务。提示会显示任务目录，之后也可用 CLI 恢复。缓存中的 `deployment-launch.log` 可查看错误详情。如果恢复报告冻结输入或运行文件已改变，重新打开 TUI 即可开始新任务。TUI 的 `--profile`、`--task`、`--language` 和 `--decision-type` 同样适用于交互模式。

## 导入 CSV 或 JSONL

先在 `question.json` 提供所有行共用的问题：

```json
{"type":"choice","instructions":"Choose the sentiment.","criteria":{"positive":"Positive","negative":"Negative"}}
```

CSV 首行为字段名，每行包含一个带标签的样本：

```csv
id,text,label,language,rationale
first,"I am happy, today",positive,en,User supplied label
second,This is bad,negative,en,User supplied label
```

```sh
decfit compare --input labels.csv --question question.json \
  --models decima-base-clean-int8-onnx-cpu,decima-base-clean-fp32-onnx-cpu \
  --output-dir comparison-002 --json
```

JSONL 使用相同字段；`state` 可以保留对象或数组：

```json
{"id":"first","state":{"message":"I am happy"},"label":"positive","language":"en","rationale":"User supplied label"}
```

每行必须提供 `label`，并且只提供 `text` 或 `state` 之一。可选字段为 `id`、`language`、`rationale`。未知字段、重复 ID、缺失标签和未知 choice 标签都会报错。默认语言为 `en`，`--language` 修改导入时的默认值。CSV 支持 UTF-8、带引号的逗号和换行、引号转义及 UTF-8 BOM。JSONL 每个非空行必须是一个对象。

Choice 标签必须与 criteria 中的名称完全一致。Noul 接受布尔值或 `yes/no`、`true/false`、`1/0`。Score 接受从零开始的序号，或 criteria 数组中的完整等级文字。 系统先匹配完整等级文字，再尝试把字符串解析为序号。CSV 标签都是字符串：若等级为 `["1","2"]`，CSV 中的 `1` 表示等级 `"1"`，即序号 0；JSONL 的 `"label":1` 则明确表示序号 1，即等级 `"2"`。导入器不会用模型输出猜测标签。

## 取消、恢复和分享

```sh
decfit compare --output-dir comparison-001 --cancel --json
decfit compare --output-dir comparison-001 --resume --json
```

`Ctrl-C` 也能取消。取消后保留固定资产和已完成报告。恢复会检查冻结输入哈希、程序、主机、CPU 环境、模型清单、报告哈希、模型和运行时实际文件，以及当前运行时版本。身份改变时必须使用新目录。恢复时若再次提供输入或模型，它们必须与冻结数据和模型顺序一致。同一任务只允许一个进程修改，普通目录不能冒充比较任务。

`summary.json` 可用于分享。它不包含原始样本、样本 ID、用户填写的任务集名称、本地路径、主机指纹或完整错误。分享前仍请检查：文件保留语言、模型、硬件类别和汇总结果。`suite.json`、`reports/`、`comparison-job.json` 和日志包含私人输入或本地信息，应留在本地。`--json` 的 stdout 只输出一个 JSON；进度和错误细节进入 stderr。比较流程不会上传数据。

候选短名单使用 Pareto 比较：Choice/Noul 错误率及 Brier，另加 Score 归一化 MAE，不计算加权总分。至少两个模型成功完成，且不存在指标取舍时，才可能给出唯一推荐。未测模型的任务质量仍为未知。逐例 HTTP P50/P95 来自不同样本各运行一次，只是观察值，不能当作稳定重复负载基准。重复负载请使用 `bench`。

## 分开校准样本和留出样本

```sh
decfit task-split --suite labels-suite.json --output-dir task-partitions \
  --holdout-percent 30 --seed experiment-001 --json
decfit compare --suite task-partitions/holdout.json --output-dir holdout-comparison --json
```

`task-split` 将规范化后相同的请求归为一组。修改 ID、语言、说明文字或 JSON 对象字段顺序，不会改变分组。同一请求出现冲突标签时会报错。命令用种子和 SHA-256 排序，把完整请求组分配到 `calibration.json` 或 `holdout.json`。百分比按请求组计算，所以样本比例可能不同。两份文件记录互不重合的请求组清单，评测时会核对。协议拒绝样本只留在原任务集，不进入划分。不能再次划分已经分组的文件。

多个样本使用同一份文档或同一条消息，但提问不同时，添加 `--group-by-state`。规范化后 `state` 一致的样本会留在同一侧，不同问题可以使用不同标签。完全相同的请求仍不能有冲突标签。此时百分比按状态组计算。它只能识别规范化后完全相同的值，无法识别改写、翻译或关联文档。

DecFit 不自动拟合温度，也不选择阈值。如需另行拟合，请只使用 calibration 部分，不要向拟合过程提供 holdout 标签。该划分只记录本地请求分离，不能证明模型从未在训练中见过类似样本，也不能证明相近模板彼此独立。

评测报告提供按语言和类型划分的错误、私人报告中的错误样本 ID、概率至少 0.9 的错误，以及固定阈值的覆盖率和错误曲线。Choice 使用选中标签的概率；Noul 使用以 0.5 分类后对应类别的概率；Score 使用概率最高的序数等级及其概率，错误表示该等级与标签不同。期望分数的 MAE 单独保留。模型自带的熵或集中度 confidence 不会被当作已校准的正确率。

曲线显示样本数，并给出错误率的 Wilson 95% 参考区间。没有样本达到阈值时，错误率和区间为未知。样本少时，即使没有观察到错误，也仍然不确定。区间采用二项观测假设；相近模板、自编标签和本地留出样本，不能证明未来错误率或安全阈值。

## 使用已有的内存和延迟观测预算

可以添加 `compare --max-memory-mib 4096 --max-latency-ms 100`。预算只影响任务短名单；所有已完成模型的原始任务指标仍保留。任务集的每个精确请求都必须有当前可比的重复负载观测，并满足全部指定预算。缺少观测为 `unknown`，观测超限为 `exceeds`，两种情况都不能进入短名单。至少两个已测模型通过预算门禁后，才可能给出唯一质量推荐。不指定预算时，比较不会额外运行基准。

获取观测的方法如下：先部署模型，将样本的 `request` 对象保存为 `request.json`，再运行：

```sh
decfit bench --request request.json --iterations 10 --warmups 2 --json
decfit --model decima-base-clean-int8-onnx-cpu plan --request request.json \
  --max-memory-mib 4096 --max-latency-ms 100 --json
```

对另一个模型，以及每个需要预算的不同请求，重复该过程。请求可省略 `model`；提供时必须与当前运行模型一致。`--request` 与 `--workload short|long` 不能同时使用。自定义记录使用 `custom-v1` 和精确请求哈希，不进入默认 short 负载的速度排名。预算证据至少需要十次成功计时和一次明确预热。原始请求和观测保存在本地私人记录中。`--json` 输出一个结果，并给出记录保存路径。

预算核对要求程序、主机、设备、固定模型和运行时身份、执行环境、端点和精确请求哈希一致。预热后 HTTP P50 不是响应期限保证。进程驻留内存采样不是强制上限、独占峰值或未来用量上界；采样覆盖不完整时仍为未知。不同评测样本各运行一次的计时不会替代这些证据。预算会冻结在比较任务内，更换预算必须使用新目录。

可分享的语言分组仅保留目录声明的 `en`、`zh`、`ja`、`multi`。自定义语言分组名称只留在私人报告中。

## 提取任务使用独立端点

对声明支持提取的绑定，可使用 `recommend --task extract`，或在 TUI 切换到 `extract`。`api-example --task extract --json` 会给出对应请求和 `/v1/extract` 地址。提取问题必须明确使用 `type: span` 或 `type: set`，不能在同一请求中混入 Choice/Noul/Score。

`bench --request extract.json` 和 `plan --request extract.json` 只有在全部问题都是提取类型时，才会选择声明的提取端点，并核对严格请求契约。基准会核对半开区间 Unicode 码点偏移与原文是否一致，以及 Set 标签和概率。私人基准记录保留该独立端点，不与 System One 混淆。带标签的任务比较及其质量指标仍只覆盖 Choice/Noul/Score。

取消检查发生在固定资产的哈希或复制边界，以及严格请求检查之间。正在执行的一次同步哈希、复制或分词检查，会先完成再响应取消。下载和 HTTP 等待使用现有异步取消路径。已完成的固定文件仍保留供恢复使用。
