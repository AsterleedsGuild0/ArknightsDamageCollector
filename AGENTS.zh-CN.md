# Repository Guidelines

## 项目概览

`arknights-damage-collector` 是一个 Windows x64 Rust 命令行程序。它以只读方式读取《明日方舟》官方 PC 客户端卫戍协议模式（`AutoChessGameMode`）中每名干员的累计伤害，把通过校验的快照追加写入本地 JSONL。只支持客户端数据布局 `2.8.01`（`record::LAYOUT = "windows-pc-2.8.01"`）。采集器的范围之外：逐击事件、悬浮窗、抓包、内存写入或注入、绕过保护、治疗量、领袖榜和队友伤害。

仓库是一个 Cargo workspace：根目录是采集器，`overlay/win32` 是 Win32 覆盖层，`gui/src-tauri` 是 Tauri GUI。GUI 按保存的设置启动覆盖层，覆盖层再启动采集器并读取其 JSONL；两者都不读取游戏内存。覆盖层只查询游戏的窗口和映像名；在 Linux 上，GUI 会读取游戏的 `/proc/<pid>/comm` 和 `/proc/<pid>/environ`，以加入其 Wine 会话。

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
- `gui/`：Tauri 2 配置 GUI（Bun、Vue 3、TypeScript、Vuetify `md3` blueprint、Pinia、vue-i18n）。`gui/src-tauri` 是 crate `arknights-damage-gui`：负责应用配置目录下的设置 JSON，以及覆盖层启动器（Windows 上直接启动；Linux 上启动到正在运行的游戏所在的 Wine/Proton 会话中）。前端位于 `gui/src`，界面文字在 `gui/src/locales/`。
- `overlay/`：实验性覆盖层，不参与采集器构建：`win32/`（crate `arknights-damage-overlay`：在关闭即结束的 Job Object 中以子进程启动采集器，采集器退出时覆盖层带着其退出摘要一起退出；追读其 JSONL 记录，并在游戏上绘制点击穿透的分层面板；界面文字在 `src/text.rs`，干员名称在由 `operators.sh` 生成的 `src/operators.rs`；`cargo test` 可在任意平台运行其记录解析和语言测试）、`quickshell/shell.qml`（niri 下读取 JSONL 记录的 layer-shell 覆盖层）、`win32-probe/`（测试分层窗口的独立 crate，不在 workspace 内）、`proton-run.sh`（在正在运行的游戏 Proton 会话中启动 Windows 程序）。用法见各文件开头注释。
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

`src/main.rs` 开头用 `compile_error!` 拒绝 Windows x86-64 以外的所有目标，所以在 Linux 或 macOS 上连 `cargo check` 都会失败；在这些平台上运行 workspace 命令时必须用 `-p` 指定包。

在任意平台上检查 workspace 的其他成员（Linux 需要 Tauri 的 WebKitGTK 依赖）：

```bash
cargo test --locked -p arknights-damage-overlay -p arknights-damage-gui
cargo clippy --locked -p arknights-damage-overlay -p arknights-damage-gui --all-targets -- -D warnings
cd gui && bun install --frozen-lockfile && bun run typecheck && bun run lint && bun run build
cd gui && bun run tauri dev                  # 带 Vite 开发服务器的 GUI
cd gui && bun run tauri build --no-bundle    # 为当前平台构建发布版 GUI
overlay/win32/operators.sh                   # 客户端更新后重新生成干员名称（需要 curl、jq）
```

在 Linux 上，用 `cargo build --locked --release --target x86_64-pc-windows-gnullvm -p arknights-damage-collector -p arknights-damage-overlay -p arknights-damage-gui` 配合 llvm-mingw 工具链可交叉构建这三个程序（把 `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` 设为其中的 `x86_64-w64-mingw32-clang`，并把它的 `bin` 加入 `PATH`；需先构建 `gui/dist`）。这样构建的程序运行时要从同目录加载 `libunwind.dll`，GUI 还要加载 `WebView2Loader.dll`；正式发布版使用 MSVC 工具链。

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
- **语言**：文档成对维护：英文版 `README.md`、`AGENTS.md`，简体中文版 `README.zh-CN.md`、`AGENTS.zh-CN.md`。修改其中一份时，要在同一次改动中同步另一种语言的版本。代码、注释、CLI 帮助和控制台文本使用英文。命令、路径和代码标识保留原文。
- **界面文字**：GUI 和覆盖层提供英文和简体中文，新增文字必须两种语言都写。GUI 文字在 `gui/src/locales/`（`en.ts` 是回退语言，`zh-CN.ts` 按它做类型检查）。GUI 命令以 `gui/src-tauri/src/error.rs` 中的 `Error` 类型拒绝，由前端翻译；只有系统自身的错误描述（`detail`）原样显示。覆盖层文字在 `overlay/win32/src/text.rs`，其 CLI 用法和参数错误仍为英文。GUI 检测系统语言（`detectLocale`），并用 `--lang` 以自己当前显示的语言启动覆盖层；只有不带 `--lang` 启动的覆盖层才自行检测 Windows 显示语言（`Lang::detect`，规则相同：中文标签除 Hant 或 TW/HK/MO 外都视为简体中文，其他语言一律用英文）。采集器的输出保持英文；覆盖层在 `text.rs` 中按原文匹配并翻译采集器的固定输出（`Status::message` 和单实例错误），修改时两处要同步。干员名称来自 `overlay/win32/src/operators.rs`；客户端更新加入新干员后要重新运行 `overlay/win32/operators.sh`，在此之前新干员显示为代号。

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
|`Cargo.toml`、`Cargo.lock`|workspace 成员、最低工具链版本、采集器依赖和 `windows-sys` 特性列表，以及 `static_vcruntime` 的 `[patch.crates-io]` 来源（其 3.0.0 发布包在 Windows 上无法解包）；整个 workspace 共用一个已提交的锁文件|
|`overlay/win32/src/app.rs`|覆盖层生命周期：采集器子进程（采集器退出时覆盖层随之退出）、查找游戏窗口、面板的焦点与指针判断、托盘（仅 Windows）|
|`gui/src-tauri/src/main.rs`、`error.rs`|Tauri 命令（`load_settings`、`save_settings`、`start_overlay`、`stop_overlay`、`overlay_status`），失败时以 `Error` 类型拒绝；退出时停止覆盖层|
|`gui/src-tauri/src/settings.rs`、`launcher.rs`|设置 JSON 及其对应的覆盖层参数；覆盖层的启动和停止。Windows：覆盖层以挂起状态启动，加入关闭即结束的 Job Object 后才开始运行；Stop 反复结束该 Job，直到其中没有仍在运行的进程。Linux：查找 Proton 会话；启动的进程带有 `ARKNIGHTS_DAMAGE_GUI=<GUI pid>`，只结束本 GUI 或已不存在的 GUI 启动的覆盖层和采集器进程（按文件名识别，因此也包括其他目录中的副本），从不结束 `wineserver` 等共享的 Wine 进程|
|`gui/src/`|Vue 应用：导航抽屉、覆盖层控制页、设置标签页、语言菜单、由种子色生成 Material 3 配色（`theme.ts`）；`i18n.ts` 配置 vue-i18n 和 Vuetify 适配器，检测系统语言并翻译命令错误|
|`overlay/win32/src/text.rs`|覆盖层的英文和简体中文文字、采集器固定输出的翻译、干员名称查询、`--lang` 取值、Windows 显示语言检测|
|`overlay/win32/src/operators.rs`、`operators.sh`|按 key 排列的干员名称（简体中文、英文），由国服游戏数据（Kengxxiao/ArknightsGameData；`char_patch_table.json` 中的其他形态会带上职业，例如 `阿米娅（近卫）`）和国际服英文名（Kengxxiao/ArknightsGameData_YoStar）生成，所用提交记录在文件开头；不要手工修改|

## 运行环境与工具

- Rust 1.90+（`rust-version`）、2024 edition、Windows x64 MSVC 工具链、PowerShell 7。Cargo 命令一律加 `--locked`。
- 采集器的依赖只有 `windows-sys` 0.61（仅在 `cfg(windows)` 下引入）、`serde`（启用 derive）、`serde_json` 和 `ctrlc`，没有开发依赖。需要新的 Win32 API 时，优先在 `Cargo.toml` 中启用 `windows-sys` 的对应特性，不要新增 crate。Tauri 及其依赖树只属于 `gui/src-tauri`。
- GUI 前端只用 Bun（不用 npm 或 pnpm），`gui/bun.lock` 已提交。ESLint 只检查正确性，格式交给 oxfmt（`bun run format`）。TypeScript 保持 6.x，因为 vue-tsc 和 typescript-eslint 需要它的 JavaScript API。`@tauri-apps/api` 和 `@tauri-apps/cli` 必须与 `tauri` crate 保持相同的次版本号，否则 Tauri CLI 拒绝构建。vue-i18n 使用 Composition API 模式，并通过 Vuetify 的 vue-i18n 适配器驱动 Vuetify 组件自带的文字。
- 默认输出目录是 `%LOCALAPPDATA%\ArknightsDamageCollector\captures`。不要提交采集记录，也不要同时运行其他读取同一游戏进程的工具。

## 测试与质量检查

- 采集器有 17 个 Rust 内置的 `#[cfg(test)]` 单元测试，用 `cargo test --locked <module>::tests` 按模块运行。覆盖层有记录解析和语言测试（`capture::tests`、`text::tests`），GUI 有设置和 Proton 会话测试（`settings::tests`、`launcher::proton::tests`），两者都能在 Linux 上运行。测试名是描述行为的短句，例如 `rejects_clock_or_object_changes_during_counter_read`。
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
