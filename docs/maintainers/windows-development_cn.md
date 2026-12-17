# Windows 开发与使用

[文档目录](../README_cn.md) · [English](windows-development.md)

解开完整 ZIP，保留 `decfit.exe`、相邻 DLL 和 `runtime-windows/`，在目录运行 `.\decfit.exe`。方向键或 j/k 选 READY 条目，Enter 进入 Detail、Deployment，再 Enter 自动部署。默认 CPU；Laya 和已验收的 Decider Q8 可用 d 切 CUDA。Decider Q4 保持 CPU。部署时 Esc 取消，失败后 Enter 重试；部署中的 q 先取消再退出，成功后的 q 保留服务。范围见 [支持矩阵](../platforms/windows-support-matrix_cn.md)。

```powershell
.\decfit.exe doctor --json
.\decfit.exe recommend --json
.\decfit.exe --model laya-typed-decisions --device cpu up
.\decfit.exe --model laya-typed-decisions api-example
# 检查固定测试输入后，执行生成的 HTTPS 请求。
.\decfit.exe bench --iterations 20
.\decfit.exe stop
.\decfit.exe --model laya-typed-decisions --offline up
.\decfit.exe --model laya-typed-decisions uninstall
```

一个缓存管理一个服务，默认只监听本机。卸载只删选中模型的受管资产，共享 llama.cpp 保留。停止核实真实映像、创建时间和命令参数。进程 Job 清理取消或故障后的子进程。损坏 DLL 从已校验归档生成新代际，不覆盖加载中的文件。Windows 外部 llama.cpp 也必须满足完整固定身份。

Decider 名称保留已有 `-cpu` 后缀，Q8 条目仍可明确选择 CUDA，例如 `decfit --model decider-2b-v11-gguf-q8-cpu --device cuda up`。Q4 的 CUDA 实验在列表可见，但一致性门槛未通过，不能一键运行。

`api-example` 在 Windows 输出可执行的 PowerShell 5.1/7 UTF-8 请求，支持最多三次临时错误重试和 Retry-After。TUI Service 的宽屏示例与 CLI 快捷请求共用格式，紧凑页面提供该命令。`up` 可从 PowerShell 重定向输出；命令结束后，后台服务继续使用自己的日志句柄。

以下仅供维护者，工具缓存位于项目 `.development-cache`，不改全局 PATH：

```powershell
.\scripts\bootstrap_windows_development.ps1
.\scripts\windows_cargo.ps1 build --release --offline --bin decfit
.\scripts\package_windows.ps1 -Executable .\target\release\decfit.exe `
  -OnnxRuntimePackage 'C:\path\to\microsoft.ml.onnxruntime.1.32.0.nupkg'
```

打包前将 `assets/windows/vcruntime-manifest.json` 指定的七个匹配 DLL 放入二进制旁 `runtime-windows/`。源为许可允许再分发的固定 VC Redist 文件。脚本校验大小和 SHA，不安装系统组件。单独 Cargo 二进制缺完整 bundle 时标 REVIEW。

完整包同时验证 CLI 根目录和 runtime-windows 的七个固定 CRT，并核对已加载模块的实际来源。运行库不可只从系统目录借用来通过验收；丢失或替换根目录 DLL 时，部署在模型下载前停止。维护者直接运行 Cargo 产物，也需要对应的完整根目录和 bundle。

在 PowerShell 中为含空格或中文字符的路径加引号。

```powershell
& '.\完整包\decfit.exe' doctor --json
```

运行中的 exe 可能被 Windows 锁住；新构建可用另一个 `--target-dir`，或先停对应服务。发布前仍需干净机器、最低系统、签名、真实下载入口和许可复核。
