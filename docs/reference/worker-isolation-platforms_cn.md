# 各平台的工作进程隔离

[文档目录](../README_cn.md) · [English](worker-isolation-platforms.md)

本文说明显式 `--isolation require` 增强模式及其资格限制。默认 `--isolation managed` 复用固定资产和适配器，不应用这些操作系统策略，保留独立的完整性、私有状态、认证 API 和受管生命周期控制。两种模式的原生推理仍分别验收。参见[保护模式](worker-isolation_cn.md)。

工作进程隔离和原生运行时验收是两项独立检查。源码构建通过，不代表系统实际执行了限制。下列 Linux 和 Windows 实现仍是候选；在原生验收通过前保持 **REVIEW**，失败后不重试无隔离模式。

父进程保留安装、下载、认证和 API。推理启动器在执行 Python 或模型运行时之前施加限制。可信 CLI、启动器及其启动依赖、系统和驱动仍属于信任基础。这不是对 CLI 中每个第三方组件的隔离。

## Linux 候选实现

可信启动器要求启用 [Landlock ABI 3 或更新版本](https://docs.kernel.org/userspace-api/landlock.html)，并以非 root 用户运行；真实及有效身份须一致，有效、许可、继承及环境能力集均须为空。只允许读取选定模型、运行时及明确的系统库和数据路径。只有新建的私有临时目录允许文件写入。初始程序和所需 ELF 加载器获得执行权限，模型及临时目录没有执行权限。

启动器在 exec 前设置 `no_new_privs` 和检查架构的 seccomp 过滤器。过滤器也拒绝权限、所有者、扩展属性和时间修改、密钥环及共享/消息 IPC，因为 Landlock 不管控全部这些操作。尚未审阅的新系统调用范围返回 ENOSYS。stat 结果及符号链接目标等元数据并不隐藏。它拒绝网络 socket、连接、绑定、监听、带目标地址的消息调用、跨进程内存访问、ptrace 和 io_uring。仅允许进程内部的 Unix 流式 socket 对。拒绝新进程，允许线程。已有标准输入、输出、错误句柄是明确保留的能力，其他继承描述符在 exec 时关闭。

Landlock 没有查询当前域身份的 API。代码会检查策略安装成功、可观察的内核状态及真实访问拒绝。私有控制文件在隔离前可读，隔离后必须拒绝读取；过宽的输入目录若包含该文件，启动会失败。原生测试仍须验证完整边界。

候选实现拒绝原生 HTTP 监听请求。Landlock 的 TCP 端口权限不能把绑定地址限制为本机回环，因此不声称支持 Julia 服务路由或 GPU 设备访问。

## Windows 候选实现

新建的[每用户、每应用 AppContainer 配置](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createappcontainerprofile)不含网络能力，也不添加回环豁免。可信代理以暂停状态创建工作进程，同时设置 AppContainer 身份、子进程限制、仅容纳一个进程的 Job，以及仅三个标准句柄。核对令牌和真实文件访问控制后才恢复执行。代理的最后一个 Job 句柄关闭时，工作进程被终止。

选定资产临时获得只读和执行 ACL。新临时目录获得写权限及低完整性标签。AppContainer 还包含自己的临时系统管理应用数据和虚拟注册表状态，因此不声称只有一个目录可写，也不声称没有创建应用状态。

原 ACL 和不跟随链接的对象句柄只保存在父进程内存中。清理不信任工作进程可写的收据。工作进程停止后的正常父进程作用域清理会尝试恢复原 ACL，并只删除本次临时应用配置。父进程被强杀或断电可能留下只读/执行 ACL 和配置，这不是异常退出后仍可靠的清理保证。原生测试须确认令牌、文件/网络/进程拒绝、ACL 恢复、配置移除和取消行为。此候选实现拒绝 HTTP 监听，不验收 CUDA 或其他 GPU 执行。

## 证据限制

已记录的候选检查使用固定 Rust 1.88 目标标准库做 x86_64 Linux/MSVC 源码类型检查，目标库仅放在维护者私有目录。这些记录保留原源码和工具身份，不代表当前优化构建已通过原生验收。便携测试在 Mac 上执行实际参数转义和 BPF 构造函数，明确使用数值常量适配。这些检查没有在原生内核上运行 Landlock、seccomp 或 AppContainer。提供了明确忽略的原生用例，忽略不等于通过。

macOS 策略和推理证据另行记录。Linux/Windows 验收须匹配 CLI、运行时、主机和策略。旧无隔离推理结果不能用于验收新策略。

来源：[Linux Landlock](https://docs.kernel.org/userspace-api/landlock.html)、[Linux seccomp](https://docs.kernel.org/userspace-api/seccomp_filter.html)、[Microsoft AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-for-legacy-applications-)、[进程属性](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute)、[应用配置创建](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createappcontainerprofile)。
