# Repository Guidelines

## 项目概览

这是一个 Windows x64 Rust 命令行采集器，读取《明日方舟》官方 PC 客户端卫戍协议模式的累计伤害，并写入本地 JSONL。支持的客户端数据布局为 `2.8.01`。不记录逐击事件，不提供悬浮窗，也不抓包。

## 架构与数据流

`Monitor` 只在找到唯一候选客户端时继续。Windows 适配层验证可执行文件身份并打开只读句柄；解码器校验布局和读数一致性，生成 `Frame`。`RoundHistory` 去重并处理结算，`Recorder` 逐行追加和刷新 JSONL。使用 UAC 时，采集子进程通过经双端验证的本地 IPC 发送有效帧，只有主进程写记录。

JSONL v1 的每行是累计快照，不是伤害增量。按 `capture_id`、`stream_id` 和 `round_marker` 分组，以该组最后一帧有效数据为观测伤害。`round_marker` 不是游戏界面上的回合编号。不要累加各帧总伤、把缺失值补成零，或把采集间隔当成结算。`counters_carried_forward` 标明计数是否沿用前一帧；文件格式不依赖 Windows 读取器。

## 关键目录

- `src/`：采集入口、Windows 适配、解码、写盘、UAC 通信及各模块的单元测试。
- `target/` 和采集输出为生成物，已被 Git 忽略。仓库没有单独的脚本、文档或测试目录。

## 开发命令

在 Windows x64 的仓库根目录运行：

```powershell
cargo build --locked
cargo fmt --check
cargo clippy --locked --all-targets
cargo test --locked
cargo run --locked -- --help
cargo run --release --locked -- --output-dir ./captures
```

用 `--help` 做不连接游戏的命令行冒烟检查。最后一条命令会启动实战采集，须先获得授权；按 `Ctrl+C` 停止。

## 代码约定与常用模式

- 使用 rustfmt。函数和字段用 `snake_case`，类型用 `PascalCase`。模块接口优先缩小到 `pub(crate)`，沿用现有状态机。
- 将 `unsafe` 限制在 Win32 调用边界，用 `OwnedHandle` 管理资源生命周期。使用 `io::Result`，保留操作阶段与 Win32 错误码，区分等待、无效快照和致命错误。
- 保持同步且有界的轮询，不引入异步运行时或依赖注入框架。通过解码器的 `Memory` trait 和采集子进程的发送闭包注入测试输入。
- UAC 必须显式启用，每次运行最多请求一次。只有指定 `--allow-uac` 且在 `open_read_handle` 阶段遇到 Win32 错误 `5`，才启动授权流程。保留 IPC 双端验证；不要加入游戏内存写入、静默提权或让采集子进程写文件的请求。
- 面向开发者和用户的文档默认使用简体中文；命令、路径和代码标识保留原文。

## 重要文件

| 路径 | 职责 |
| --- | --- |
| `src/main.rs` | 命令行入口、`Monitor`、停止信号和单实例保护 |
| `src/windows.rs`、`src/battle.rs` | 客户端身份验证和进程连接；布局解码与帧一致性校验 |
| `src/uac.rs`、`src/worker.rs` | 授权、经验证且有界的 IPC、子进程采集生命周期 |
| `src/record.rs` | JSONL v1 字段、回合记录和逐行刷新 |
| `README.md`、`Cargo.toml`、`Cargo.lock` | 用法和数据格式；工具链要求和依赖锁定 |

## 运行环境与工具

使用 Rust 1.90+（2024 版）、Windows x64 MSVC 工具链，以及带有已提交锁文件的 Cargo；Windows 命令用 PowerShell 7。Win32 绑定用 `windows-sys`，序列化用 `serde` 和 `serde_json`，不需要 Node.js 或 Bun。采集输出默认位于 `%LOCALAPPDATA%\ArknightsDamageCollector\captures`，不要提交记录，也不要同时运行读取同一游戏进程的其他工具。

## 测试与质量检查

测试使用 Rust 内置的 `#[cfg(test)]` 模块。按改动范围运行，例如 `cargo test --locked battle::tests`，或把过滤器换成 `record::tests`、`uac::tests`。涉及相应路径时，覆盖读取过程中发生变化或格式错误的帧、换轮与结算、JSONL 刷新、授权触发条件，以及不完整或超大的 IPC 消息。测试样本、临时文件和本地管道都不需要启动游戏或弹出 UAC。真实取数与结算需在明确授权后实测，不能用离线通过代替。仓库未配置覆盖率门槛或 CI。
