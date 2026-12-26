# Repository Guidelines

## 项目概览

`arknights-damage-collector` 是一个 Windows x64 Rust 命令行程序。它以只读方式读取《明日方舟》官方 PC 客户端卫戍协议模式（`AutoChessGameMode`）中每名干员的累计伤害和治疗量；战斗中还读取己方已部署干员所在的地块。通过校验的快照由本地管道传输，可选批量写入 JSONL。只支持客户端数据布局 `2.8.01`（`record::LAYOUT = "windows-pc-2.8.01"`）。采集器的范围之外：逐击事件、悬浮窗、抓包、领袖榜和队友伤害。

仓库是一个 Cargo workspace：根目录是采集器，`overlay/win32` 是 Win32 覆盖层，`gui/src-tauri` 是 Tauri GUI。GUI 按保存的设置启动覆盖层，覆盖层再启动采集器并从标准输出而非文件读取 JSONL；两者都不读取游戏内存。覆盖层只查询游戏的窗口和映像名；在 Linux 上，GUI 会读取游戏的 `/proc/<pid>/comm` 和 `/proc/<pid>/environ`，以加入其 Wine 会话。GUI 通过 HTTPS 下载干员名称表，即 MAA 的 `battle_data.json`。

## 架构与数据流

采集器是单个二进制 crate。其模块都在 `src/main.rs` 中声明，跨模块共享的条目用 `pub(crate)`。

1. `collect()` 先检查进程的完整性级别：低于中等时（`uac::below_medium_integrity`）以 `check_integrity` 报错退出，因为这样的进程看不到以管理员身份启动的游戏。无客户端时每 500 ms 检查一次。连接后，两个读取线程在每次读取前通过读取句柄查询客户端的退出码，统计线程每秒重新做一次进程发现：Proton 下一次进程快照约占 wineserver 3 ms，一次退出码查询约 5 µs。`windows::discover()` 按可执行文件名精确匹配 `Arknights.exe`，返回 `Target::{Idle, MultipleGames, Game(pid)}`。有多个客户端时不会挑选其中一个。
2. `Monitor::step()` 管理连接。`Reporter` 在提示变化时打印，`Stream::dispatch` 按顺序发送每次阶段变化，包括同一批提权消息内的所有变化。遇到新 PID 时，`Game::attach()` 依次执行：
   1. 打开受限查询句柄。
   2. 检查映像文件名、映像位于本地磁盘（盘符路径且该盘不是 `DRIVE_REMOTE`，在打开文件之前检查）、x64 PE32+ 头和 Authenticode 发布者 `Shanghai Hypergryph Network Technology Co., Ltd.`。任一项不通过、没有有效签名，或查询句柄被 Win32 `5` 拒绝的进程都按 `Unsupported` 处理。
   3. 打开 `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ` 句柄，用 `CompareObjectHandles` 防止 PID 被复用。
   4. 定位同目录下的 `GameAssembly.dll` 映像。

   每次新连接都会执行 `stream_id += 1` 并使用新的 `RoundHistory`。
3. `sampling::Sampler` 在浮窗模式下调用 `Decoder::sample_stats()`，独立采集时调用 `Decoder::sample()`。`worker::classify()` 将 `Snapshot::{Waiting, State(Phase), Live(Frame)}` 分别转为一条 `worker::Message`，`Snapshot::Skipped` 不产生消息。遇到 `Snapshot::Interrupted(frame)` 时，先发送 `Message::Frame(frame)`，再发送 `Message::State(Phase::Uncertain)`，使中断前后的速率分开计算。预加载和开始过渡报告不带分组的 `Starting`。只有 `MAIN` 确认己方参战后才开启分组，即使此时还没有计数。普通战斗的己方完成标记、当前战斗状态的完成标记或 `END` 可以结算已有分组。联防和 Boss 战不使用普通战斗的己方完成标记。阶段不写入 JSONL。
4. `Message::Frame` 先经过 `RoundHistory::observe()` 去重，结算时沿用计数，再交给 `Recorder::publish()` 发布。
5. 提权路径：`uac::Session::launch()` 用 `ShellExecuteExW("runas")` 启动同一个可执行文件，附带隐藏参数 `--uac-reader <token> <parent_pid> <game_pid>`。子进程运行 `worker::serve()`，通过命名管道发送 `Message`；主进程每次轮询最多读取 8 条。**只有主进程写文件。**

错误的处理结果由 `io::ErrorKind` 和原始 Win32 错误码决定：

|条件|结果|
|---|---|
|连接或采样返回 `Unsupported`|`Monitor::reject()`：该 PID 保持 `Notice::Locked`，直到客户端退出或出现其他 PID|
|采样时出现 `InvalidData`、`UnexpectedEof` 或 Win32 `299`/`487`/`998`|转为 `Message::InvalidFrame`，状态为 `Phase::Rechecking`，不写入|
|读取被并发修改：战斗时钟前进，或列表、字典、条目在两次读取之间发生变化（`stable()`，`ErrorKind::Interrupted`）|`sampling` 立即重读一次（时钟刚前进后，这次读取几乎独占整个时钟周期）；若仍被并发修改，返回 `Snapshot::Skipped`：不发消息，也不算中断；像漏掉一次轮询一样丢弃本次读数，不写入，镜头目标保持不变。镜头读取线程保留上一个镜头位姿|
|`Snapshot::Waiting`，或连接返回 `Ok(None)`|状态为 `Phase::Loading`，下次轮询重试|
|采样时出现其他错误，且游戏在 3 s 内退出（`sampling::EXIT_GRACE`，通过读取句柄轮询）：正在退出的游戏在退出码设置之前读取就会失败（Wine 下为拒绝访问）|视为游戏已退出：回到等待客户端，不算致命错误|
|`open_read_handle` 阶段的原始 Win32 错误 `5`|唯一的 UAC 触发条件：当前进程必须未提权且 UAC 策略允许；否则报错退出|
|其他错误，包括取消 UAC（`1223`）|致命：`run()` 返回错误，进程以退出码 1 结束|

JSONL v5 规则（见 `src/record.rs`、`README.zh-CN.md`）：

- 每行是一份累计快照（`schema_version: 5`），不是增量。按 `(capture_id, stream_id, round_marker)` 分组，从最后一行取各干员的伤害和 `healing`。不要把各帧相加，也不要把治疗量计入伤害。
- 可选的 `local_seat` 记录已确认的己方席位号（`> 0`）。可选的 `instances` 保存按 `(player_index, card_uid)` 唯一标识的单实例累计统计（含 `key`、`card_uid`、`player_index` 与五项累计计数）；内置只读采集器省略此字段，空结算帧沿用计数时与 `operators` 一并沿用。每行的 `operators` 都不为空：`RoundHistory` 丢弃只有 `instances` 的实时帧；结束帧则保留这些实例，并沿用上次的 `operators`。
- 外置采集器的 `board.units` 可以包含其他席位的干员。哪些地块属于聚合行只由 `UnitTile::is_local` 判定（副本数、GUI 棋盘、聚合标签、镜头匹配键和固定视角）。帧中有 `instances` 时，已标识但没有记录的地块不显示标签，绝不回退到聚合行。
- 可选的 `board.camera` 保存独立采集时通过校验的 `CameraPose`。使用浮窗时，内置采集器改用 `camera_link`；只有该通道没有当前布阵的镜头时（例如使用外置采集器），浮窗才读取 `board.camera`。镜头移动不产生统计消息、序号间隔或归档记录。
- 可选的帧级字段 `board` 含 `level`（关卡路径）、`width`、`height`（地图宽、高的格数）及 `units`。每个干员条目含 `key`、从左数的 `col`、从上数的 `row`、地块高度类型 `height`（0 为地面，1 为高台），以及可选的 `card_uid` 和 `player_index`。结算时或棋盘未能一致读取时省略 `board`。
- `sequence` 是流内的采样顺序，包含只有状态的采样。连续重复的相同战斗帧只算一次观测。`round_marker` 按数据中心、席位、游戏回合和战斗类型分组。对局身份变化、重启、时钟回退或战斗中计数重置时新开分组；结算修正不换组。
- 未从已观察到的空表开始连续采集己方数据时，非空表标记为 `estimated`。表指针缺失不算清空。结算沿用计数时保留原有标记。
- `counters_carried_forward: true` 表示结束帧出现时计数表已消失，其计数沿用同一轮的最后一帧。之后如果出现非空的结算帧，会作为修正记录下来。
- 缺失数据不补零。文件格式与平台无关。修改字段等于修改协议，需要提升 `schema_version`，并同时更新 `README.md` 和 `README.zh-CN.md` 中的字段表。

## 关键目录

- `src/`：采集器的全部代码。单元测试位于各文件末尾的 `#[cfg(test)] mod tests`。
- `gui/`：Tauri 2 配置 GUI（Bun、Vue 3、TypeScript、Vuetify `md3` blueprint、Pinia、vue-i18n）。`gui/src-tauri` 是 crate `arknights-damage-gui`：负责应用配置目录下的设置 JSON、应用数据目录下的干员名称表，以及覆盖层启动器（Windows 上直接启动；Linux 上启动到正在运行的游戏所在的 Wine/Proton 会话中），启动器总会传 `--allow-uac`。前端位于 `gui/src`，界面文字在 `gui/src/locales/`。
- `overlay/`：实验性覆盖层，不参与采集器构建。`win32/`（crate `arknights-damage-overlay`）在关闭即结束的 Job Object 中启动采集器，追读其 JSONL，采集器退出时覆盖层带着其退出摘要一起退出。每个组件都是游戏窗口上独立的点击穿透分层窗口。上一场的统计保留到己方下一场战斗开始或 `keepSeconds` 到期（`0` 表示不限时）。其他工具：`quickshell/shell.qml`（niri 下读取 JSONL 记录的 layer-shell 覆盖层）、`win32-probe/`（workspace 外的独立分层窗口探针）、`proton-run.sh`（在游戏的 Proton 会话中运行 Windows 程序）。用法见各文件开头注释。
- `scripts/dist-linux.sh [dir]`：构建 Linux 发布目录（Linux 版 GUI；用固定版本、校验过 SHA-256 并缓存在 `~/.cache/adc-toolchain` 的 llvm-mingw 交叉编译的 Windows 版覆盖层和采集器；`libunwind.dll`；最新的 `operators.json` 及 MAA 的许可证；`LICENSE`、`THIRD-PARTY-NOTICES.txt`、生成的 `THIRD-PARTY-LICENSES.txt` 和 llvm-mingw 的许可证），输出到 `dist/` 或 `dir`，所有步骤成功后才逐个文件用重命名替换。
- 生成物（`target/`、`dist/`、`captures/`、`*.jsonl`）已被 Git 忽略。仓库没有 `tests/`、`docs/` 目录，也没有 CI、工具链版本锁定或 rustfmt/clippy 配置。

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
cargo run --release --locked -- --allow-uac  # 无终端时显式允许请求 UAC；实战采集仍须授权
```

`src/main.rs` 开头用 `compile_error!` 拒绝 Windows x86-64 以外的所有目标，所以在 Linux 或 macOS 上连 `cargo check` 都会失败；在这些平台上运行 workspace 命令时必须用 `-p` 指定包。

在任意平台上检查 workspace 的其他成员（Linux 需要 Tauri 的 WebKitGTK 依赖）：

```bash
cargo test --locked -p arknights-damage-overlay -p arknights-damage-gui
cargo clippy --locked -p arknights-damage-overlay -p arknights-damage-gui --all-targets -- -D warnings
cd gui && bun install --frozen-lockfile && bun run typecheck && bun run lint && bun run build
cd gui && bun run tauri dev                  # 带 Vite 开发服务器的 GUI
cd gui && bun run tauri build --no-bundle    # 为当前平台构建发布版 GUI
curl -fsSLo target/release/operators.json https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main/resource/battle_data.json   # 随程序附带的名称表
scripts/dist-linux.sh ~/adc-dist             # 把 Linux 版 GUI 与 Windows 版覆盖层、采集器放进同一目录（默认 dist/）
```

在 Linux 上，用 `cargo build --locked --release --target x86_64-pc-windows-gnullvm -p arknights-damage-collector -p arknights-damage-overlay -p arknights-damage-gui --features tauri/custom-protocol` 配合 llvm-mingw 工具链可交叉构建这三个程序（把 `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` 设为其中的 `x86_64-w64-mingw32-clang`，并把它的 `bin` 加入 `PATH`；需先构建 `gui/dist`；不加 `tauri/custom-protocol` 时 GUI 会成为 dev 构建，加载 `http://localhost:5173` 而不是内嵌 `gui/dist`，因此 `gui/src-tauri/build.rs` 会让这样的 release 构建失败）；`scripts/dist-linux.sh` 会为覆盖层和采集器完成这一步。这样构建的程序运行时要从同目录加载 `libunwind.dll`，GUI 还要加载 `WebView2Loader.dll`；正式发布版使用 MSVC 工具链。

## 代码约定与常用模式

- 使用 rustfmt 默认格式。函数和字段用 `snake_case`，类型用 `PascalCase`。私有辅助函数名称简短，例如 `require`、`stable`、`invalid`、`unsupported`、`owned`、`wide`、`stage`。不要引入 `anyhow` 或 `thiserror`。
- **错误处理**：统一使用 `io::Result`。程序行为取决于 `ErrorKind` 和 `raw_os_error()`，所以在错误分类完成之前不要把它转成字符串（参见 `AttachFailure::should_request_uac`、`worker::classify`）。用 `stage("snake_case_stage", err)` 补充上下文，例如 `discover_process`、`open_read_handle`、`sample_frame`、`write_capture`、`uac_channel`。采集子进程的失败通过 IPC 以 `Message::Failure { stage, os_error, detail }` 传回。
- **解码校验**（`src/battle.rs`）：
  - `require(cond, "static reason")` 生成 `InvalidData` 错误；`stable(cond, "static reason")` 表示游戏在读取过程中改了这个值，生成并发修改错误（`ErrorKind::Interrupted`，见 `battle::torn`）。
  - 每个指针都用 `pointer()` 检查地址范围和 8 字节对齐；每个托管对象都检查 IL2CPP 类名和命名空间。IL2CPP 类不会移动也不会改名，所以由解码器及其镜头目标共享的 `Classes` 记住每个（类指针、类名、命名空间）是否匹配：之后同类对象只需读一次，而不是四次。它还保存类型元数据链接（TypeInfo 槽、类的父类和静态存储），这些一旦设置就不再改变，所以 `link()` 只在它们还没有值时读取。
  - 读取开销按调用次数计算，而不是按字节（Proton 下每次 `ReadProcessMemory` 约 15 µs）。对象头和要用的字段一次读完（`fields()`）；列表先一次读出类和表头，再一次读出底层数组的类、长度和各行（`list()`、`pair_list()`），复核列表时比较表头（含版本号）。
  - 每次统计采样都在一个 `Session` 中进行。`FetchPlan` 将对局和视角的读取与己方数据的读取分开，只有确认 `View::Local` 后才预取己方数据。预取己方数据前直接读取战斗时钟。可变计数数组必须在读到对应列表头后直接读取，不能按上次计划的地址顺序预取。读完计数后复核列表版本和时钟。
  - 每个阶段内，相距不超过 4 KiB 的读取合并为一次（这样的范围最多跨两页，每页都含有已成功读过的字节），首尾相接或重叠的读取不论多长也合并。每个预取的字节只供首次读取使用一次，所以复核总是重新读内存。预取失败或过期只会让读取回到内存。解码器还会记住上次存放卫戍协议管理器的单例存储槽位并优先查看；管理器只有一个，所以结果与从头扫描相同，却不必读取它之前其他单例的类。解码器同样保留计数器各行的键（`RowKeys`）：行列表的表头（含版本号）和各行与上次采样相同，就说明列表没有被修改，各行一直引用着同样的不可变键字符串，无需再读。
  - 卫戍协议视角的复核会重新读取 `phase()` 读过的字节（`Trace`，按同样方式合并），只有字节变化时才重新推导。每次复核先把对局身份字段、这些字节和计数来源的字段（各对象的类及其引用）合并为一轮比对；只有出现变化时才按原有顺序逐项精确复核（先是推导视角时经过的字典和列表，它们变化按读取被并发修改处理，然后是计数来源、视角和对局身份），之后再读时钟。`phase()` 同样推迟这些集合的复核，推导出错时若某个集合已经变化，按读取被并发修改处理。计数器和部署推迟各自的稳定性复核（`holding`、`deferring`）：干员行、其列表头、每个计数器列表的指针和列表头，在所有计数器读完后一起复核（按同样方式合并）。单位管理器、有效槽位、卡片行、每张已部署卡片和角色的绑定字段及其地块，以及地图（来源引用、网格头和边界、地块数量，以及用于定位的网格与地块字节）和卡片索引，并入最后一次复核的合并比对（`Placement`）；只有出现变化时才逐项精确复核：部署变化按读取被并发修改处理，地图、地图来源或卡片索引变化则省略棋盘。被接受的帧中没有任何计数器或站位在读取后发生过变化；推导出错时若某个暂存的读取已经变化，按读取被并发修改处理。合并后的范围无法整体读取时，逐个读取比对，因此合并读取不会改变结果。类型元数据的读取不经过会话。
  - 使用有上限的定长缓冲区（`MAX_ROWS = 128`、`MAX_KEY = 110`）。
  - `BattleController.playerSide` 表示战斗区域对应的阵营，不是阶段或玩家席位。读取计数前先核对卫戍协议状态、`selfPlayerIndex`、观战索引和己方是否独占统计阵营。普通战斗还要检查己方席位的 `SelfBattleRoundStatus`。观战或当前阵营归属不清时不读取计数。切回己方后恢复采集，将可能混入其他视角的计数标为估算。
  - 复核干员条目、列表头、计数来源和卫戍协议归属，再核对对局身份、状态、阵营和时钟（`Decoder::read` 中的 `check`）。任一项不一致就拒绝整帧。读取被并发修改不算数据错误：时钟前进，以及列表、字典、条目或单位槽位在两次读取之间变化，都用 `stable` 报告，解码器返回 `Snapshot::Skipped`。Wine 下每次读取约 15 µs，一次数百次读取的战斗采样经常会跨过 30 Hz 的战斗时钟。对局身份、状态、阵营、视角、计数来源和指针的变化仍用 `require`，有两个例外：读取过程中视角变成同一场对局的已结束状态，或已结束状态继续推进（阵营被释放或 HUD 回合数前进）（`View::ends`），按读取被并发修改处理，下一次轮询再读取结束状态；只读状态、不读计数的轮询不归属任何数据，其间视角或对局发生变化同样按读取被并发修改处理。尝试读取可选棋盘后，即使没读到棋盘，也要再次复核计数来源、视角和对局。读取棋盘期间时钟前进是允许的：计数已在自己的时钟周期内通过复核，而每次读取都保持不变的站位在该周期同样成立；时钟回退仍然拒绝。棋盘读取被并发修改时跳过整次轮询，除非复核发现归属已变，所以帧不会因为读取被并发修改而缺少棋盘。`CameraTarget::read` 先读时钟（不得低于下限），在读取镜头前后用 `same_view` 核对观战索引和卫戍协议状态机，读完镜头后再按统计线程核实过的对局一次性核对对局身份、阵营和时钟；每次统计轮询都会重新核实归属和布阵，并替换或撤销镜头目标。若因归属变化等原因复核报错，用 `Snapshot::Interrupted` 返回已验证的计数，省略棋盘。
  - `Reader::board` 将 `runtimeCard2Chess` 与 `UnitManager.<characters>` 中的有效槽位（`m_items` 前 `<count>` 项）交叉核对。要求 `ChessInst.playerIndex` 属于己方、阵营一致、卡片键与两个对象的 `cardUid` 一致，且 `Character` 的 ID 以 `char_` 开头。部署的单位也可能属于派生自 `Character` 的类，例如 `Token`（`derives`）；召唤物的键不以 `char_` 开头，因此不会放上棋盘，也不会导致整个棋盘读取失败。
  - 沿 `m_rootTile` → `Tile._data` → `TileData.heightType` 读取高度类型。在 `MapData.tiles` 中找到地块数据的索引，再在 `MapData.map`（按行排列的 `Int16[,]`）中查找唯一对应的格子。找不到唯一格子就跳过该单位，不猜位置。棋盘读取或校验失败只令 `board: None`，不丢弃伤害帧；有效槽位、卡片、部署或地块在读取过程中变化，按读取被并发修改处理。
  - 新的对局（战斗后的联合防守，或下一回合）可能比游戏清空上一场结束时的计数表早大约一次轮询进入 `MAIN`。同一张表在另一场对局下仍保存着已结束分组的原样计数时，报告 `Starting`，不开启新分组。已结束的分组为此保留其计数。反过来，一回合的最后一场战斗结束时，HUD 回合数会在完成标志出现前后几个时钟周期内前进，而战斗和时钟仍在继续：只要控制器相同、时钟前进且计数延续，尚未结束的分组就跟随进入下一个 HUD 回合（`Engagement::continues`），并得到结束帧。已结束的分组照旧结算，不会在新回合下读取其计数表。
  - 格式错误的数据既不算 `Waiting`，也不当成零。有两种看似不匹配、实为不存在的情况：回合之间替换战斗场景时，控制器单例约一秒内仍指向已不再是 `BattleController` 的内存，此时按 `Waiting` 处理，不算读取失败；新战斗的控制器也可能先于卫戍协议管理器出现在单例存储中，此时按 `Loading` 处理。
- **布局常量**：
  - `src/battle.rs` 顶部的 `ROOT_RVA`、各偏移和上限对应客户端 `2.8.01`，包括棋盘布局（`MAP_DATA`、`UNIT_MANAGER`、`LEVEL_ID`、`CHARACTERS`、`UNIT_ITEMS`、`UNIT_COUNT`、`UNIT_SIDE`、`UNIT_ID`、`ROOT_TILE`、`TILE_DATA`、`HEIGHT_TYPE`、`MAP_GRID`、`MAP_TILES`、`ARRAY_BOUNDS`、`MAX_UNITS`、`MAX_MAP_SIDE`、`MAX_LEVEL`）。布局变化时同步更新 `record::LAYOUT` 及两份 README 注明的支持版本。
  - `CharAdvancedStats` 槽位：物理 `1`、法术 `2`、真实 `3`、治疗 `4`（`healing`）、元素 `5`；忽略槽位 `0`。
  - 只保留以 `char_` 开头的键。
- **`unsafe`**：只允许出现在 Win32 调用处。`src/windows.rs` 为每个 `unsafe` 块写了 `// SAFETY:` 注释；`src/uac.rs` 以及 `src/main.rs` 中 `single_instance()` 的大部分 `unsafe` 块没有。新获得的句柄要立即包装成 `OwnedHandle`（参见 `uac::owned`）。其他资源使用 RAII 守卫（`TrustState`、`ComApartment`、`SecurityDescriptor`）。
- **采集器并发**：连接游戏的进程（含提权路径）使用原生统计线程和镜头线程，共享同一个通过验证的只读 `Game`。统计采样（`sampleHz`，默认 20）使用容量为 8 的有序消息队列。只有统计线程持有 `Decoder`，只有父进程分配观测序号和写盘。镜头检测（`cameraHz`，默认 60）和浮窗绘制（`refreshHz`，默认 25）独立调度。三项均为 1–100 Hz，跳过错过的周期。丢失己方视角时立即失效，切换目标时丢弃尚未完成的旧镜头读取，正常停止时先排空统计队列。
- **测试注入点**：`battle::Memory`、`worker::serve` 的 `send` 闭包、`Consent::may_launch` 的 `is_elevated` 闭包。
- **状态管理**：状态放在明确的枚举和小结构体里，例如 `Status`、`Source::{Local, Elevated}`、`Attached`、`Consent(bool)`、`Decoder { tracking, round }`、`RoundHistory { last }`。需要新状态时扩展这些类型，不要额外添加零散的布尔标志。
- **语言**：文档成对维护：英文版 `README.md`、`AGENTS.md`，简体中文版 `README.zh-CN.md`、`AGENTS.zh-CN.md`。修改其中一份时，要在同一次改动中同步另一种语言的版本。代码、注释、CLI 帮助和控制台文本使用英文。命令、路径和代码标识保留原文。
- **界面文字**：GUI 和覆盖层提供英文和简体中文，新增文字必须两种语言都写。GUI 文字在 `gui/src/locales/`（`en.ts` 是回退语言，`zh-CN.ts` 按它做类型检查）。GUI 命令以 `gui/src-tauri/src/error.rs` 中的 `Error` 类型拒绝，由前端翻译；只有系统自身的错误描述（`detail`）原样显示。覆盖层文字（含组件名称）在 `overlay/win32/src/text.rs`，其 CLI 用法和参数错误仍为英文。
  - GUI 用 `detectLocale` 从后端 `system_languages` 返回的列表检测系统语言（`locale.rs`：Windows 上为显示语言列表，Linux 上先取 `LANGUAGE`，再取 `LC_ALL`、`LC_MESSAGES` 或 `LANG`），不使用 `navigator.languages`，因为 WebKitGTK 只给出其中第一项。GUI 用 `--lang` 以自己当前显示的语言启动覆盖层。覆盖层从标准输入接收 `lang <code>` 切换语言、`update <json>` 更新组件设置和布局修订号、`edit on` 或 `edit off` 切换编辑模式。只有不带 `--lang` 启动的覆盖层才自行检测 Windows 显示语言（`Lang::detect`，规则相同：中文标签除 Hant 或 TW/HK/MO 外都视为简体中文，其他语言一律用英文）。
  - 采集器单独运行时输出英文。覆盖层为子进程设置 `ARKNIGHTS_DAMAGE_OVERLAY_EVENTS=1`，通过 stderr 接收 `adc-state ` 事件。`src/protocol.rs` 定义共享的阶段、事件和协议版本。按流编号和采样序号匹配事件与快照，不依赖到达先后。`text.rs` 按类型翻译阶段，按英文原文翻译提示和固定错误。干员名称来自 `--operators` 指定的 MAA `battle_data.json` 或随附的 `operators.json`，缺失时显示代号。

必须保持的约束：

- **进程访问**：仅请求 `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ`。
- **身份校验**：发布者、PE 头和句柄身份的校验都要在打开读取句柄之前完成。存在多个 `Arknights.exe` 进程时，不从中挑选。
- **UAC**：
  - 默认仅当标准输入、标准输出和标准错误都连接终端时允许请求 UAC。`--allow-uac` 和 `--no-uac` 优先于默认策略，且不能同时使用。后台覆盖层仅在收到 `--allow-uac` 时转发；GUI 每次点“启动”都会传入。
  - 每次运行最多请求一次，因为 `Consent` 在启动子进程之前就已消耗。
  - 只按上表中的条件触发。
  - 不静默提权；用户取消后不再重试。
- **IPC**：
  - 提权的采集子进程从不写文件。
  - 保留双向身份验证：管道客户端的 PID 必须等于主进程启动的子进程；管道服务端的 PID 必须等于主进程，且原生映像路径与子进程相同。
  - 同时保留 32 位十六进制随机令牌、受保护的 DACL、`PIPE_REJECT_REMOTE_CLIENTS`、10 s 握手超时，以及 `u32` 小端长度前缀分帧（载荷 1 B 至 64 KiB）。
- **写盘**：覆盖层的 `recordCaptures` 默认关闭，独立命令行默认归档。统计线程在首次采样前和记录开关变更时，将 `Message::Recording` 和观测结果放进同一有序队列。处理开关不消耗采样序号。父进程缓存完整的 JSONL 记录（最多 32 MiB），第一次写出非空批次时才用 `create_new` 创建 `<epoch_nanos>-<pid>.jsonl`。结算、切换分组、退出模式或游戏、正常停止、关闭记录或达到缓存上限时写盘。提权子进程绝不写文件。
- **单实例**：通过命名互斥体 `Local\ArknightsDamageCollector` 保证只运行一个实例。

## 重要文件

|路径|职责|
|---|---|
|`src/main.rs`|平台限制、参数解析、`run`/`collect` 循环、`Monitor`、`Consent`、单实例互斥体|
|`src/windows.rs`|进程发现、客户端身份校验（PE、Authenticode）、`Game` 连接、基于 `ReadProcessMemory` 的 `Memory` 实现|
|`src/battle.rs`|布局常量、`Memory` trait、`Decoder`、结构与稳定性校验|
|`src/battle/garrison.rs`|Windows PC 2.8.01 卫戍协议状态机、己方出战、结算与棋子归属|
|`src/worker.rs`、`src/sampling.rs`|`Message`、分类、提权 `serve` 循环、独立读取线程、定时与有界传输|
|`src/camera_link.rs`|通过会话内私有共享内存传输最新镜头。仅在管道认证后将随机令牌传给提权进程。投影前匹配流、分组和布阵，不能用匹配键代替归属校验。|
|`src/uac.rs`|提权检测、`runas` 启动、命名管道和就绪事件、握手、消息分帧|
|`src/record.rs`|`Frame`/`OperatorDamage`/`OperatorInstance`、含 `UnitTile` 条目和 `CameraPose` 的可选 `Board`、`RoundHistory`、`Recorder`、JSONL v5 的 `Entry`|
|`README.md`、`README.zh-CN.md`|用户文档（英文、简体中文）：用法、UAC 行为、组件及 JSONL v5 字段表；两份内容保持一致|
|`LICENSE`、`THIRD-PARTY-NOTICES.txt`|项目采用 GPL-3.0-or-later（各 `Cargo.toml` 和 `gui/package.json` 的 `license`）。声明文件列出移植或随包分发的第三方内容（镜头模型、MAA 名称表；macOS 应用另见 `macos/THIRD-PARTY-NOTICES.txt`）。两个发布脚本都运行 `scripts/third-party-licenses.js <output> <target>=<packages>...` 生成 `THIRD-PARTY-LICENSES.txt`：各程序在其目标平台上链接的 crate（取自 `cargo metadata --filter-platform` 的普通依赖，不含过程宏和构建脚本）以及前端 `dependencies` 及其全部依赖的许可证；某个依赖既没有许可名称也没有许可文件时脚本失败；包内不带许可文件的依赖（少数 crate，如 `webview2-com`）会连同许可名称、仓库和发布时的修订号单独列出，并注明未收录其许可文本。许可文件从包内任意位置收集，因为有的只适用于包的一部分；`gui/tests/licenses.test.js`（由 `bun test tests` 运行；它让 Cargo 离线解析本机目标，因此需要本机构建 GUI 时已下载的 crate，或先运行 `cargo fetch --locked`）检查其中一个位于 crate 根目录之下的文件。`dist-linux.sh` 另把 llvm-mingw 的许可证放为 `LLVM-MINGW-LICENSE.txt`。两个发布脚本都把这两个文件和 `MAA-OPERATORS-LICENSE.txt` 一起放进发行包；移植或随包分发新内容时要补充条目|
|`AGENTS.md`、`AGENTS.zh-CN.md`|本指南的英文版和简体中文版；两份内容保持一致|
|`Cargo.toml`、`Cargo.lock`|workspace 成员、最低工具链版本、采集器依赖和 `windows-sys` 特性列表，以及 `static_vcruntime` 的 `[patch.crates-io]` 来源（其 3.0.0 发布包在 Windows 上无法解包）；整个 workspace 共用一个已提交的锁文件|
|`overlay/win32/src/capture.rs`|只读取 JSONL v5。分开记录伤害和 `healing`（以及可选按 `(player_index, card_uid)` 键控的 `instances` 供 `head_targets` 逐实例匹配），仅在 `Phase::Capturing` 阶段提供由 `board` 解析的 `Placement`。曲线图保留 605 秒游戏时间的样本；若有更早的样本，还保留位于截止点或更早的一个基准样本。同一游戏时间的镜头变化替换最新样本。DPS/HPS 选取至少 5 秒前的最近样本，否则用最早样本；跨度不足 1 秒不计算|
|`overlay/win32/src/config.rs`、`options.rs`|组件配置：`--config <file>` 读取的就是 GUI 保存为 `overlay` 的 camelCase JSON 对象。部分配置与默认值合并后再限制取值范围。`meter`（伤害统计）、`status`（状态行）和 `curve`（曲线图）的位置按游戏客户区内的可用范围取比例；`heads`（干员标签）跟随地块，没有独立位置。各组件均有缩放、不透明度、背景和文字样式|
|`overlay/win32/src/view.rs`|纯布局：用绘制指令 `Op` 组成组件的 `Picture`，由 `Measure` 提供文字宽度。开启 `smooth`（默认开启）时，曲线图的每条线是经过各游戏时间分桶平均值的 Steffen 单调三次曲线，桶宽约 8 像素（秒数取 2 的幂，并按游戏时钟对齐，滚动时曲线不会抖动），首尾仍是精确的采样点，不会越过数据范围。`gui/src/linePath.ts` 用同样的方法画 GUI 的趋势线：可悬停的趋势图经过每个点，迷你图经过分桶平均值。`view::head` 将每个选中的指标排成一行：伤害和占比的名称取自 `text.rs`，DPS 和 HPS 在两种语言中都保留缩写。名称排在一列，下一列的数值左对齐，整个标签在干员头顶居中显示。可在任意平台构建和测试|
|`overlay/win32/src/paint.rs`|GDI 在背景色上不透明绘制。只有颜色与背景色完全相同的像素采用背景 alpha，再将组件不透明度计入每个预乘像素。Wine 配合 xwayland-satellite 会把 alpha 为 0 的像素画成黑色，因此 alpha 最低为 1。在 Windows 上，被遮挡的像素在预乘后清零|
|`overlay/win32/src/game.rs`|在 Windows 上，只要游戏可见且未最小化、未被隐藏，即使游戏失焦也显示组件。`covering` 每次循环只枚举一次游戏前方的窗口，按普通可见窗口的可见边框计算遮挡，跳过最小化窗口和点击穿透的分层窗口。若游戏不在窗口层叠顺序中，则隐藏组件。不以其他窗口为基准调整层叠顺序：以管理员权限的窗口作为 `hWndInsertAfter` 调用 `SetWindowPos` 可能返回错误码 5。也不将游戏设为 owner，否则会共享输入队列。Wine 下保留编辑模式之外的前台限制，以及首次显示窗口时的指针限制|
|`overlay/win32/src/widget.rs`|每个组件或标签一个分层窗口。平时点击穿透；有独立位置的组件在编辑模式下通过鼠标捕获实现拖动（`windows-sys` 特性 `Win32_UI_Input_KeyboardAndMouse`）。`widget::Input::Press` 携带 `WM_LBUTTONDOWN` 给出的按下位置，以组件左上角为原点，作为拖动偏移量|
|`overlay/win32/src/camera.rs`|用与当前布阵匹配的最新已验证镜头投影 Arknights-Tile-Pos（MIT）地块模型，隐藏画面外的标签。只支持 55 × 36 格的 `act3autochess` 地图及宽高比不小于 16:9 的客户区。通道和当前帧都没有镜头时，仅在通道已确认视角且所有己方干员都位于同一标定区域时使用 `VIEWS`：己方棋盘第 28–35 行或第 1–4 行（第 38–44 列），全景竞技场第 13–20 行或第 23–26 行（第 19–35 列）。不沿用上一帧镜头|
|`overlay/win32/src/app.rs`|采集器子进程生命周期、游戏窗口查找、焦点与指针判断、Windows 托盘，以及从标准输入读取 `options::Command` 的线程。编辑模式下，已启用且有独立位置的组件带边框和名称显示，无数据时使用 `Board::sample()`。Windows 上被按住的组件跟随指针。Linux 的 Wine 下，组件窗口留在原处，一份可点击穿透的副本（`Game.ghost`）跟随指针，松开后组件才移到副本的位置。Xwayland 将指针下方的窗口位置加上指针在窗口内的位置，作为报告的指针坐标。过去在鼠标按住时移动窗口，也会改变报告的指针坐标，导致组件远远跑在鼠标前面。拖动只上报改动的位置字段；滚轮缩放（每格 1.1 倍）只上报 `scale`。上报行包含最近应用的表单修订号，例如 `layout {"revision":3,"layout":{"meter":{"x":0.2}}}`。标签窗口复用，每次循环重新定位，不可拖动|
|`gui/src-tauri/src/main.rs`、`error.rs`、`locale.rs`|Tauri 命令以 `Error` 类型报告错误。`start_overlay` 启动后通过 `update` 发送已保存的设置；`save_settings` 先写文件，再向运行中的覆盖层发送 `update`（发送失败返回 `Error::OverlayConfig`）。`set_overlay_edit` 发送编辑模式命令（`Error::OverlayEdit`）；`overlay_status` 报告 `OverlayStatus::Running { editing }`，覆盖层退出后则报告展平的 `Exited(Exit)`，其中包含本次退出的序号、版本、操作系统、采集器的预期路径、GUI 启动的程序及其参数、退出码和错误信息。“覆盖层”页只在用户点击复制时用 `gui/src/report.ts` 把这些事实组成排查报告，任何出错退出都提供，包括没有退出码或错误信息的情况；`copy_text` 仅由 Rust 通过 `tauri-plugin-clipboard-manager` 把文本写入剪贴板，因此 WebView 不需要新的剪贴板权限。`Session.lifecycle` 持有覆盖层标准输入（`launcher::Input`），串行执行启停和标准输入命令；轮询仅短暂持有 `Session.overlay` 锁；`Session.language` 保存最新的语言，拿到 `lifecycle` 的命令应用它。其他命令：`load_settings`、`stop_overlay`、`system_languages`、`operator_table`、`save_operators`。退出时停止覆盖层；再次启动时 `tauri-plugin-single-instance` 将已有 GUI 切到前台|
|`gui/src-tauri/src/settings.rs`|`Settings.overlay` 按不透明的 `serde_json::Map` 保存。`save_settings` 以 `base` 比较有独立位置的组件的 `x`、`y`、`scale`：未改动的字段保留磁盘值，且不发给运行中的覆盖层。`Session.settings` 串行处理写入和通知；其中的 `LayoutOrder` 会丢弃已被更新的表单保存改写的上报字段。接受的变化合并到 `settings.json` 的 `overlay.widgets`。GUI 通过 `overlay-layout` 按顺序收到已保存的布局变化；覆盖层上报写盘失败则发出 `overlay-layout-error`|
|`gui/src-tauri/src/launcher.rs`|通过管道在专用线程中读取标准输出的 `layout` 行。子进程退出后，Stop 最多等待 `LAYOUT_DRAIN`（2 秒）供读取线程收尾。Windows：以挂起状态启动并加入关闭即结束的 Job Object；Stop 反复结束该 Job，直到其中没有仍在运行的进程。Linux：查找当前用户拥有的那一个 `Arknights.exe` 进程所在的 Proton 会话（`proton::own`；忽略其他用户的进程）；启动的进程带有 `ARKNIGHTS_DAMAGE_GUI=<GUI pid>`。只结束本 GUI 或已不存在的 GUI 启动的覆盖层和采集器进程（按文件名识别，包括其他目录中的副本，或按浮窗传给所有采集器的选项识别），从不结束 `wineserver` 等共享的 Wine 进程|
|`gui/src/overlayConfig.ts`、`gui/src/components/`|默认值与 `config.rs` 同步，`fillOverlay` 补全用于显示的设置。“设置 > 覆盖层”列出组件并提供保留时长滑块（`OverlaySettings`、`TextStyleFields`、`ColorField`、`StatFields`、`WidgetSlider`）。`stores/settings.ts` 将布局改动同时应用到已保存设置和草稿；控制页的编辑模式开关使用 `stores/overlay.ts`|
|`gui/src/`|Vue 应用：导航抽屉、覆盖层控制页、设置标签页、语言菜单、由种子色生成 Material 3 配色（`theme.ts`）；`i18n.ts` 配置 vue-i18n 和 Vuetify 适配器，检测系统语言并翻译命令错误；`stores/operators.ts` 在启动时和用户点击时下载干员名称表|
|`gui/src-tauri/src/operators.rs`、`gui/src/stores/operators.ts`、`tauri.conf.json`|干员名称表的更新。WebView 依次从 GitHub、jsDelivr、自定义地址下载 MAA 的 `battle_data.json`，使用 `fetch(url, { cache: 'no-cache' })`：raw.githubusercontent.com 不向脚本暴露 `ETag`，也拒绝 CORS 预检请求，因此由 WebView 自己校验其缓存副本。`save_operators` 只在内容含有带名称的 `char_` 条目且与已保存副本不同时，才原子写入应用数据目录。超过 8 MiB（`operators::MAX_BYTES`）的名称表报 `Error::OperatorsTooLarge`，超过 64 个字符的名称视为缺失；前端的 `download` 收到同样大小即停止接收，覆盖层的 `names.rs` 使用相同的两项限制。`operators::current` 为 `operator_table` 和 `start_overlay` 选择名称表：先用下载的副本，否则用随附的副本，损坏的会被跳过并报告。CSP 的 `connect-src` 为此放行 `https:`，且必须保留 `'self' ipc: http://ipc.localhost`，否则 `invoke` 会失效|
|`overlay/win32/src/text.rs`、`names.rs`|覆盖层的英文和简体中文文字、采集器固定输出的翻译、`--lang` 取值、Windows 显示语言检测；从 `battle_data.json` 读取干员名称（`char_` 条目的 `name`、`name_en`、`profession`，逐个字段读取，形状不符的条目会被跳过而不是让整个文件失败，GUI 的校验也按同样方式读取；同名但职业不同的干员带上职业，例如 `Amiya (Guard)`）。覆盖层不会因名称表退出：`names::load` 依次尝试 `--operators`、随附的名称表，最后显示代号；无法读取或没有任何干员的名称表会被跳过（与 GUI 的规则一致），原因写到 stderr|

## 运行环境与工具

- Rust 1.90+（`rust-version`）、2024 edition、Windows x64 MSVC 工具链、PowerShell 7。Cargo 命令一律加 `--locked`。
- 采集器的依赖只有 `windows-sys` 0.61（仅在 `cfg(windows)` 下引入）、`serde`（启用 derive）、`serde_json` 和 `ctrlc`，没有开发依赖。需要新的 Win32 API 时，优先在 `Cargo.toml` 中启用 `windows-sys` 的对应特性，不要新增 crate。Tauri 及其依赖树只属于 `gui/src-tauri`；插件有 `tauri-plugin-single-instance` 2.x（在 Linux 上使用会话 D-Bus）和 `tauri-plugin-clipboard-manager` 2.x。后者只从 Rust 调用（`copy_text`）：在 niri 下实测时，WebKitGTK 的 `navigator.clipboard.writeText` 返回成功，文字却没有进入剪贴板，而插件写入成功。下载在 GUI 的 WebView 中进行，由它自带 TLS 和代理处理；不要引入 Rust HTTP 客户端。
- GUI 前端只用 Bun（不用 npm 或 pnpm），`gui/bun.lock` 已提交。ESLint 只检查正确性，格式交给 oxfmt（`bun run format`）。TypeScript 保持 6.x，因为 vue-tsc 和 typescript-eslint 需要它的 JavaScript API。`@tauri-apps/api` 和 `@tauri-apps/cli` 必须与 `tauri` crate 保持相同的次版本号，否则 Tauri CLI 拒绝构建。vue-i18n 使用 Composition API 模式，并通过 Vuetify 的 vue-i18n 适配器驱动 Vuetify 组件自带的文字。
- 默认输出目录是 `%LOCALAPPDATA%\ArknightsDamageCollector\captures`。不要提交采集记录。

## 测试与质量检查

- 采集器：用 `cargo test --locked -p arknights-damage-collector -- --list` 列出内置单元测试；传入测试名或模块名即可筛选。覆盖层在任意平台运行的测试有 `capture::tests`、`config::tests`、`view::tests`、`camera::tests`、`names::tests`、`options::tests`、`text::tests`；`app::tests` 仅在 Windows 上运行。GUI 的设置、系统语言、名称表和 Proton 会话测试可在 Linux 上运行（`settings::tests`、`locale::tests`、`operators::tests`、`launcher::proton::tests`）。测试名是描述行为的短句，例如 `rejects_clock_or_object_changes_during_counter_read`。
- 安装 Qt Quick Test 后，运行 `qmltestrunner -input overlay/quickshell/tests` 即可验证 Quickshell 伤害面板，无需启动 niri 或游戏。
- 测试夹具：
  - `battle::tests::Scene`：基于稀疏字节表的 `Memory` 实现，读取缺失字节会返回错误，而不是零；已登记对象（对象头指向已登记的类，或列表的底层数组）内部除外：一次分配是连续的，未设置的字段在 `OBJECT_SPAN` 范围内读作零。由于读取会一次取多个字段，竞争包装按读取覆盖的地址修改结果（`covers`、`byte_at`、`patch`）；触发条件依赖首次读取顺序的测试会清空 `Decoder::plan`。`Scene::board` 添加地图和单位，用于测试有效槽位、地块查找，以及省略棋盘但保留计数的情形。`Racing` 在读取伤害后修改后续读取结果；`Denied` 总是返回 `PermissionDenied`。
  - `record::tests`：使用以 PID 和时间命名的临时目录，测试结束时删除。
  - `uac::tests`：在同一进程内使用真实的本地命名管道，另外用内存数据测试消息解析器。
- 测试不启动游戏，不弹出 UAC，不需要管理员权限，也不联网。
- 离线测试覆盖不到：与实际客户端布局的兼容性、针对真实客户端的发布者校验、跨进程提权，以及 `worker::serve` 循环。真实取数与结算在实战对局中验证。
- 改动相关代码时，测试应覆盖：
  - 读取过程中发生变化或格式错误的帧。
  - 换轮、结算和沿用计数。
  - JSONL 刷新。
  - UAC 触发条件。
  - 被截断或超大的 IPC 消息。
- 没有覆盖率门槛，也没有 CI。
