# 终端界面

[文档目录](../README_cn.md) · [English](tui-spec.md)

## 首次部署

运行 `decfit` 打开 Browse。`>` 标出当前任务推荐的配置。`decfit --model <id>` 可指定初始选项。没有符合条件的模型时，请查看 Browse 显示的原因，在 Detail 检查具体条件。

![M4 Pro 上的模型列表，当前选中 Coba。](../brand/browse.svg)

| 页面 | 按键 | 操作 |
| --- | --- | --- |
| 1 Browse | `↑` `↓` 或 `j` `k` | 选择模型。按 `Enter` 查看详情。 |
| 2 Detail | `Enter` | 查看来源、许可、运行时、资源需求和任务限制，然后进入部署页。 |
| 3 Deployment | `Enter` | 部署 `READY` 模型，或在失败后重试。 |
| 4 Service | `a` | 发送任务示例。按 `Enter` 或 `Esc` 返回连接信息。 |
| 5 Help | `1`–`5` 或 `Tab` | 切换到指定页面或下一页。 |

部署时，DecFit 检查主机、下载固定文件、校验 SHA-256 并准备运行时。界面显示阶段、字节数和用时。模型忙时可在启动时限内重试。核实实际设备并让每个声明的接口通过真实推理后才显示成功。Service 页列出实际设备、本地 HTTPS 地址和获取完整 JSON 的 `request` 命令。测试提取功能时，选择 Extract 并部署支持提取接口的模型。

- `Esc` 取消正在进行的部署。`q` 先取消再退出。部署成功后，`q` 退出并保留服务。
- `s` 停止服务。`b` 测速。`l` 查看日志。失败时请查看出错阶段、错误代码和恢复步骤。
- 在 Deployment 页按 `u` 停止并移除选中的受管模型。其他模型和共享工具会保留。

## 查找模型

按 `/` 搜索名称、模型系列或后端。按 `Enter` 应用，按 `Esc` 清空。`f` 切换过滤条件。`t` 切换决策、重排序、分类、视觉或提取任务。`g` 切换语言。`p` 在决策模式下切换 choice、noul 和 score 的组合。`d` 选择设备或显示需要检查的原因。

`READY` 和 `ONE-CLICK` 表示可部署。`CANDIDATE` 和 `RESEARCH` 展示尚不能安装的上游候选。`REVIEW` 表示存在主机、任务或部署限制。`MOCK` 是占位项。任务适用性和接入状态分开显示。仅满足硬件条件无法安装模型。

按 `r` 切换策略。Balanced 依据内存门槛和下载大小选择。Fastest 需要可比的本机实测。Quality 使用完全相同的带标签任务集。缺少证据时显示未知。参见[模型选择](../models/model-selection_cn.md)和[保护模式](../reference/worker-isolation_cn.md)。

## 导入请求或比较模型

在 Browse 或 Detail 按 `i`，输入 JSON 请求或带标签任务集路径。单条请求会打开部署计划，不启动服务。按 `Esc` 后可选择其他模型，按 `v` 检查其计划。

在 Browse 按 `c`，用已加载的任务集比较 CPU 模型。决策模式下尚无任务集时会提示导入。比较使用单独的缓存和端口，依次启动模型。选中已完成结果后按 `Enter` 打开部署页，再按 `Enter` 部署。按 `Esc` 取消后，可在同一会话按 `c` 恢复。状态提示给出在 CLI 中恢复所需的目录。详见[任务对比](../models/task-comparison_cn.md)。

## 界面样例

[浏览](../tui/browse-80x24.txt) · [部署](../tui/deployment-80x24.txt) · [帮助](../tui/help-80x24.txt) · [全部界面](../tui/)

`decfit tui --snapshot browse` 输出 110×36 的界面。添加 `--compact` 输出 80×24，用 `--snapshot-host mac|linux|windows` 指定示例主机，用 `--select <id>` 选择模型。`--snapshot service --sample-running --sample-response` 使用固定数据。样例不发送推理请求。修改交互后，用 `python3 scripts/generate_tui_snapshots.py --bin /absolute/path/to/decfit` 更新[快照](../tui/)。核对两种尺寸，并在实际平台验证部署、取消、恢复、API 请求、停止和卸载。
