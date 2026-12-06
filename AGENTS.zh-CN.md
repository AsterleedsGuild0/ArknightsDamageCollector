# Repository Guidelines

## 项目概览

`arknights-damage-collector` 是一个 Windows x64 Rust 命令行程序。它以只读方式读取《明日方舟》官方 PC 客户端卫戍协议模式（`AutoChessGameMode`）中每名干员的累计伤害，把通过校验的快照追加写入本地 JSONL。只支持客户端数据布局 `2.8.01`（`record::LAYOUT = "windows-pc-2.8.01"`）。不在范围内：逐击事件、悬浮窗、抓包、内存写入或注入、绕过保护、治疗量、领袖榜和队友伤害。

## 架构与数据流

整个项目是单个二进制 crate。所有模块都在 `src/main.rs` 中声明，跨模块共享的条目用 `pub(crate)`。

1. `collect()` 用 `thread::park_timeout` 每 500 ms 轮询一次。`windows::discover()` 按可执行文件名精确匹配 `Arknights.exe`，返回 `Target::{Idle, MultipleGames, Game(pid)}`。有多个客户端时不会挑选其中一个。
2. `Monitor::step()` 是状态机，返回 `Status`，只在状态变化时打印。遇到新 PID 时，`Game::attach()` 依次执行：
   1. 打开受限查询句柄。
   2. 检查映像文件名、x64 PE32+ 头和 Authenticode 发布者 `Shanghai Hypergryph Network Technology Co., Ltd.`。
   3. 打开 `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ` 句柄，用 `CompareObjectHandles` 防止 PID 被复用。
   4. 定位同目录下的 `GameAssembly.dll` 映像。

   每次新连接都会执行 `stream_id += 1` 并使用新的 `RoundHistory`。
3. `worker::sample()` 调用 `Decoder::sample(&impl Memory, Image)`，得到 `Snapshot::{Waiting, Live(Frame)}`。`worker::classify()` 再把结果转换为 `worker::Message`。
4. `Message::Frame` 先经过 `RoundHistory::observe()` 去重，结算时沿用计数，再交给 `Recorder::append()` 写入。
5. 提权路径：`uac::Session::launch()` 用 `ShellExecuteExW("runas")` 启动同一个可执行文件，附带隐藏参数 `--uac-reader <token> <parent_pid> <game_pid>`。子进程运行 `worker::serve()`，通过命名管道发送 `Message`；主进程每次轮询最多读取 8 条。**只有主进程写文件。**

错误的处理结果由 `io::ErrorKind` 和原始 Win32 错误码决定：

|条件|结果|
|---|---|
|连接或采样返回 `Unsupported`|`Monitor::reject()`：该 PID 保持 `Status::Locked`，直到客户端退出或出现其他 PID|
|采样时出现 `InvalidData`、`UnexpectedEof` 或 Win32 `299`/`487`/`998`|转为 `Message::InvalidFrame`，状态为 `Status::Rechecking`，不写入|
|`Snapshot::Waiting`，或连接返回 `Ok(None)`|状态为 `Status::Loading`，下次轮询重试|
|`open_read_handle` 阶段的原始 Win32 错误 `5`|唯一的 UAC 触发条件；还需指定 `--allow-uac`，且当前进程未提权|
|其他错误，包括取消 UAC（`1223`）|致命：`run()` 返回错误，进程以退出码 1 结束|

JSONL v1 规则（见 `src/record.rs`、`README.zh-CN.md`）：

- 每行是一份累计快照，不是增量。按 `(capture_id, stream_id, round_marker)` 分组，组内最后一行就是观测到的伤害。不要把各帧相加。
- `round_marker` 是解码器内部的分组标记，不是游戏界面上的回合号。对局身份变化，或帧号、游戏时间回退时，它会递增。
- `counters_carried_forward: true` 表示结束帧出现时计数表已消失，其计数沿用同一轮的最后一帧。之后如果出现非空的结算帧，会作为修正记录下来。
- 缺失数据不补零。文件格式与平台无关。修改字段等于修改协议，需要提升 `schema_version`，并同时更新 `README.md` 和 `README.zh-CN.md` 中的字段表。

## 关键目录

- `src/`：采集器的全部代码。单元测试位于各文件末尾的 `#[cfg(test)] mod tests`。
- `overlay/`：实验性覆盖层，不参与采集器构建：`win32/`（独立 crate `arknights-damage-overlay`：在关闭即结束的 Job Object 中以子进程启动采集器，追读其 JSONL 记录，并在游戏上绘制点击穿透的分层面板；`cargo test` 可在任意平台运行其记录解析测试）、`quickshell/shell.qml`（niri 下读取 JSONL 记录的 layer-shell 覆盖层）、`win32-probe/`（测试分层窗口的独立 crate）、`proton-run.sh`（在正在运行的游戏 Proton 会话中启动 Windows 程序）。用法见各文件开头注释。
- 生成物（`target/`、`captures/`、`*.jsonl`）已被 Git 忽略。仓库没有 `tests/`、`scripts/`、`docs/` 目录，也没有 CI、工具链版本锁定或 rustfmt/clippy 配置。

## 开发命令

在 Windows x64 的 PowerShell 7 中，从仓库根目录运行：

```powershell
cargo build --locked
cargo fmt --check
cargo clippy --locked --all-targets
cargo test --locked
cargo test --locked battle::tests            # 单个模块：main|battle|record|uac|windows|worker
cargo run --locked -- --help                 # 离线冒烟检查，不连接游戏
cargo run --release --locked -- --output-dir ./captures   # 实战采集：须先获得明确授权；按 Ctrl+C 停止
cargo run --release --locked -- --allow-uac  # 仅在普通运行输出 open_read_handle 和 os error 5 之后使用
```

`src/main.rs` 开头用 `compile_error!` 拒绝 Windows x86-64 以外的所有目标，所以在 Linux 或 macOS 上连 `cargo check` 都会失败。安装 rustup 目标 `x86_64-pc-windows-msvc` 后，加 `--target` 交叉检查也许能完成类型检查，但未经验证。

## 代码约定与常用模式

- 使用 rustfmt 默认格式。函数和字段用 `snake_case`，类型用 `PascalCase`。私有辅助函数名称简短，例如 `require`、`invalid`、`unsupported`、`owned`、`wide`、`stage`。不要引入 `anyhow` 或 `thiserror`。
- **错误处理**：统一使用 `io::Result`。程序行为取决于 `ErrorKind` 和 `raw_os_error()`，所以在错误分类完成之前不要把它转成字符串（参见 `AttachFailure::should_request_uac`、`worker::classify`）。用 `stage("snake_case_stage", err)` 补充上下文，例如 `discover_process`、`open_read_handle`、`sample_frame`、`write_capture`、`uac_channel`。采集子进程的失败通过 IPC 以 `Message::Failure { stage, os_error, detail }` 传回。
- **解码校验**（`src/battle.rs`）：
  - `require(cond, "static reason")` 生成 `InvalidData` 错误。
  - 每个指针都用 `pointer()` 检查地址范围和 8 字节对齐；每个托管对象都检查 IL2CPP 类名和命名空间。
  - 使用有上限的定长缓冲区（`MAX_ROWS = 128`、`MAX_KEY = 110`）。
  - 解码后重新读取引用链、列表头、状态和时钟；读取期间数据有变化的帧一律拒绝。
  - 格式错误的数据既不算 `Waiting`，也不当成零。
- **布局常量**：
  - `src/battle.rs` 顶部的 `ROOT_RVA` 和各字段偏移对应客户端 `2.8.01`。修改时要同步更新 `record::LAYOUT`，以及 `README.md`、`README.zh-CN.md` 中注明的支持版本。
  - 伤害槽位：物理 `1`、法术 `2`、真实 `3`、元素 `5`。槽位 `4` 是治疗，槽位 `0` 忽略。
  - 只保留以 `char_` 开头的键。
- **`unsafe`**：只允许出现在 Win32 调用处。`src/windows.rs` 为每个 `unsafe` 块写了 `// SAFETY:` 注释；`src/uac.rs` 以及 `src/main.rs` 中 `single_instance()` 的大部分 `unsafe` 块没有。新获得的句柄要立即包装成 `OwnedHandle`（参见 `uac::owned`）。其他资源使用 RAII 守卫（`TrustState`、`ComApartment`、`SecurityDescriptor`）。
- **并发**：同步、单线程、有界轮询。`main.rs` 和 `worker.rs` 各自定义了 `POLL_INTERVAL`（500 ms）。提权路径每次轮询最多读取 8 条消息，每次轮询的 IPC 读取量也有上限。不要引入异步运行时、依赖注入框架或额外线程；除主线程外，只有 `ctrlc` 的处理线程。
- **测试注入点**：`battle::Memory`、`worker::serve` 的 `send` 闭包、`Consent::may_launch` 的 `is_elevated` 闭包。
- **状态管理**：状态放在明确的枚举和小结构体里，例如 `Status`、`Source::{Local, Elevated}`、`Attached`、`Consent(bool)`、`Decoder { last, round }`、`RoundHistory { last }`。需要新状态时扩展这些类型，不要额外添加零散的布尔标志。
- **语言**：文档成对维护：英文版 `README.md`、`AGENTS.md`，简体中文版 `README.zh-CN.md`、`AGENTS.zh-CN.md`。修改其中一份时，要在同一次改动中同步另一种语言的版本。代码、注释、CLI 帮助、控制台和错误文本使用英文。命令、路径和代码标识保留原文。

必须保持的约束：

- **只读**：进程访问权限不超过 `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ`。不使用 `WriteProcessMemory`，不注入，不绕过保护。
- **身份校验**：发布者、PE 头和句柄身份的校验都要在打开读取句柄之前完成。存在多个 `Arknights.exe` 进程时，不从中挑选。
- **UAC**：
  - 必须显式指定 `--allow-uac` 才会启用。
  - 每次运行最多请求一次，因为 `Consent` 在启动子进程之前就已消耗。
  - 只按上表中的条件触发。
  - 不静默提权；用户取消后不再重试。
- **IPC**：
  - 提权的采集子进程从不写文件。
  - 保留双向身份验证：管道客户端的 PID 必须等于主进程启动的子进程；管道服务端的 PID 必须等于主进程，且原生映像路径与子进程相同。
  - 同时保留 32 位十六进制随机令牌、受保护的 DACL、`PIPE_REJECT_REMOTE_CLIENTS`、10 s 握手超时，以及 `u32` 小端长度前缀分帧（载荷 1 B 至 64 KiB）。
- **写盘**：收到第一条被接受的观测时，记录器才用 `create_new` 创建 `<epoch_nanos>-<pid>.jsonl`，从不覆盖已有文件。每次写入一个 JSON 对象和一个换行符，随即刷新。
- **单实例**：通过命名互斥体 `Local\ArknightsDamageCollector` 保证只运行一个实例。

## 重要文件

|路径|职责|
|---|---|
|`src/main.rs`|平台限制、参数解析、`run`/`collect` 循环、`Monitor`、`Consent`、单实例互斥体|
|`src/windows.rs`|进程发现、客户端身份校验（PE、Authenticode）、`Game` 连接、基于 `ReadProcessMemory` 的 `Memory` 实现|
|`src/battle.rs`|布局常量、`Memory` trait、`Decoder`、结构与稳定性校验|
|`src/worker.rs`|`Message` 传输枚举、`sample`/`classify`、提权子进程的 `serve` 循环|
|`src/uac.rs`|提权检测、`runas` 启动、命名管道和就绪事件、握手、消息分帧|
|`src/record.rs`|`Frame`/`OperatorDamage`、`RoundHistory`、`Recorder`、JSONL v1 的 `Entry`|
|`README.md`、`README.zh-CN.md`|用户文档（英文、简体中文）：用法、UAC 行为、JSONL v1 字段表；两份内容保持一致|
|`AGENTS.md`、`AGENTS.zh-CN.md`|本指南的英文版和简体中文版；两份内容保持一致|
|`Cargo.toml`、`Cargo.lock`|最低工具链版本、依赖、`windows-sys` 特性列表；锁文件已提交|

## 运行环境与工具

- Rust 1.90+（`rust-version`）、2024 edition、Windows x64 MSVC 工具链、PowerShell 7。Cargo 命令一律加 `--locked`。
- 依赖只有 `windows-sys` 0.61（仅在 `cfg(windows)` 下引入）、`serde`（启用 derive）、`serde_json` 和 `ctrlc`，没有开发依赖。需要新的 Win32 API 时，优先在 `Cargo.toml` 中启用 `windows-sys` 的对应特性，不要新增 crate。项目不使用 Node.js 或 Bun。
- 默认输出目录是 `%LOCALAPPDATA%\ArknightsDamageCollector\captures`。不要提交采集记录，也不要同时运行其他读取同一游戏进程的工具。

## 测试与质量检查

- 共 17 个 Rust 内置的 `#[cfg(test)]` 单元测试，用 `cargo test --locked <module>::tests` 按模块运行。测试名是描述行为的短句，例如 `rejects_clock_or_object_changes_during_counter_read`。
- 测试夹具：
  - `battle::tests::Scene`：基于稀疏字节表的 `Memory` 实现，读取缺失字节会返回错误，而不是零。`Racing` 在读取伤害后修改后续读取结果；`Denied` 总是返回 `PermissionDenied`。
  - `record::tests`：使用以 PID 和时间命名的临时目录，测试结束时删除。
  - `uac::tests`：在同一进程内使用真实的本地命名管道，另外用内存数据测试消息解析器。
- 测试不启动游戏，不弹出 UAC，不需要管理员权限，也不联网。
- 离线测试覆盖不到：与实际客户端布局的兼容性、针对真实客户端的发布者校验、跨进程提权，以及 `worker::serve` 循环。真实取数与结算必须在获得授权的实际对局中验证，离线测试通过不等于验收通过。
- 改动相关代码时，测试应覆盖：
  - 读取过程中发生变化或格式错误的帧。
  - 换轮、结算和沿用计数。
  - JSONL 刷新。
  - UAC 触发条件。
  - 被截断或超大的 IPC 消息。
- 没有覆盖率门槛，也没有 CI。
