# 卫戍协议伤害采集器

[English](README.md) | 简体中文

独立的 Windows x64 Rust 控制台程序。只读取《明日方舟》本体官方 PC 客户端卫戍协议中每名干员的累计伤害和治疗，以及战斗中己方已部署干员所在的格子，不采集网络流量，不生成逐击日志。首个适配对象是 PC `2.8.01` 的战斗布局；其他游戏版本及未通过校验的读数不属于支持范围。

**只读不是无风险。** 读取游戏进程可能违反游戏用户协议或触发保护机制。程序不修改或注入游戏，不尝试绕过保护，也不会为采集器主进程提权。采集器只防止自身多开；请勿同时使用其他读取同一游戏进程的工具。

## 运行

需要 Rust 1.90+、Windows x64 MSVC 工具链。手动启动一次即可等待游戏及开战；不注册服务、计划任务或开机自启，按 Ctrl+C 停止。

采集器以低于中等的完整性级别运行时会报错退出，因为这样的进程看不到以管理员身份启动的游戏，否则只会一直等待。原因可能是程序文件带有 Low 完整性标签，通常继承自所在文件夹（`icacls <文件夹>` 会列出 `Mandatory Label\Low Mandatory Level`）：请把程序移到其他文件夹，或用 `icacls <文件夹> /setintegritylevel (OI)(CI)Medium` 改回中等完整性；也可能是启动它的环境本身以低完整性运行（例如沙箱）：请改从普通终端或资源管理器启动。

```powershell
cargo run --release --locked
cargo run --release --locked -- --output-dir ./captures
```

默认只有标准输入、标准输出和标准错误都连接到终端时，采集器才可能请求 UAC 授权。任一标准流未连接到终端时，遇到拒绝访问只会报错并以非零退出码结束，不会弹窗。流之间的重定向不一定会断开终端连接，例如在 `cmd.exe` 中用 `2>&1`，标准错误仍可能连到终端。用 `--no-uac` 可禁止弹窗，即使无人值守的任务继承了终端句柄也一样。没有终端时，可用 `--allow-uac` 显式允许请求授权。两个参数不能同时使用。

采集器总是先用当前权限尝试。只有自身未提权、且打开已验证的官方客户端只读句柄时出现 `open_read_handle` 和 `os error 5`，才可能请求授权。每次运行最多请求一次；取消后会报错退出，不再重试。批准后，只有只读子进程提权，主进程仍负责写 JSONL。退出主进程会断开子进程的数据通道。

记录默认放在 `%LOCALAPPDATA%\ArknightsDamageCollector\captures`。只有收到含干员计数的有效帧才创建文件。每条记录写完即刷新，读端可以打开正在写入的文件；尾部尚未写完的一行应等待或忽略，不能当零值。

## GUI 与覆盖层（实验性）

即使从终端单独启动覆盖层，它也会在后台启动采集器，不让采集器连接终端输入输出。若希望采集器能请求授权，请给覆盖层传入 `--allow-uac`。

`arknights-damage-gui` 是设置窗口兼启动器。在“覆盖层”页按保存的设置启动 `arknights-damage-overlay.exe`；覆盖层再启动采集器，并在游戏窗口上用组件显示战斗数据（见下文）。GUI 总是带 `--allow-uac` 启动采集器，因此 Windows 拒绝读取句柄时（例如游戏以管理员身份运行），采集器会请求一次 UAC 授权，以启动只读子进程。采集器退出时（例如已有另一个采集器在运行，或取消了 UAC 提示），覆盖层也会退出，GUI 显示原因，再点“启动”即可重试。点“停止”或关闭 GUI 会结束覆盖层和采集器，并等两者都退出后才返回。GUI 异常退出时，Windows 会把它们一起结束；在 Proton 下它们会在游戏关闭时停止，下次点“启动”时也会先被结束。不是由 GUI 启动的覆盖层和采集器永远不会被停止。在 Windows 上，只要游戏窗口仍在屏幕上且未最小化，即使游戏失焦，组件也继续显示。挡在游戏前面的普通窗口也会遮住组件的对应部分。在 Proton 下，除编辑模式外，组件只在游戏处于活动状态时显示。一场战斗结束后，组件在备战和事件期间继续显示这场的伤害，直到下一场战斗开始时清空；想更早清空，可在“覆盖层”标签页设置战斗结束后的保留时长。“设置”页有三个标签页：覆盖层（各个组件，以及上一场伤害的保留时长）、记录（记录目录的绝对路径）与干员名称（见下文）。设置保存在应用配置目录下的 `settings.json` 中。同一时间只运行一个 GUI：再次启动时会把已打开的窗口切到前台。Wayland 合成器可能不允许它获得焦点，此时窗口只会请求用户注意。

每个组件都是一个独立的点击穿透窗口。伤害统计列出每名干员的伤害、按最近 5 秒游戏时间计算的每秒伤害和每秒治疗，以及在本轮伤害中的占比，并用条形表示占比。状态行显示采集器的状态。曲线图画出最近 10 到 600 秒内的每秒伤害、每秒治疗或累计伤害，可以每名干员一条线，也可以所有干员合成一条。战斗中，标签在每名己方已部署干员的头顶居中显示，每个选中的指标占一行：左列是名称（伤害、DPS、HPS 或占比），右列的数值左对齐。采集器读取的游戏统计表按干员区分；部署两个相同干员时，两处标签都显示两者的合计数据。“覆盖层”标签页可以开关每个组件，设置它的缩放、不透明度和背景，各段文字的字体、字号、粗细和颜色，以及显示哪些内容；点“保存”后会立即应用到正在运行的覆盖层。要移动伤害统计、状态行或曲线图，请在覆盖层运行时打开“覆盖层”页的“编辑模式”：这些组件只要已开启就会带边框和名称显示，没有战斗时用示例数据。拖动可移动组件，在组件上滚动滚轮可缩放。Windows 上组件会跟随指针；Linux 的 Wine 下，按住鼠标时组件留在原处，一份可点击穿透的副本跟随指针，松开后组件才移到副本的位置。GUI 会保存每次移动。位置按游戏窗口的比例记录，因此窗口大小改变后组件会跟着移动。干员标签没有自己的位置，用的是 [Arknights-Tile-Pos](https://github.com/yuanyan3060/Arknights-Tile-Pos)（MIT）的镜头模型和按卫戍协议三期战斗截图标定的两个镜头位置。覆盖层按己方干员所在的地图行选镜头：第 28–35 行是己方棋盘，第 13–20 行是与对手共用的竞技场，后者按全景视角标定。棋盘上没有己方干员、己方干员分布在两处或有干员站在上述范围以外时，都不显示标签。覆盖层不读取游戏的实时镜头，因此查看干员详情或切换到竞技场的其他视角时，标签会错位。标签只在这些地图的战斗中显示，且游戏窗口的宽高比需不小于 16:9；以后的赛季如果换了棋盘或镜头，需要重新标定。单独运行的覆盖层可以用 `--config <文件>` 读取同样的配置，即 `settings.json` 中的 `overlay` 对象；它从标准输入接收 `config <json>` 和 `edit on`、`edit off`，每次移动都会在标准输出写一行 `layout`。

GUI 和覆盖层提供英文和简体中文界面。默认跟随系统语言：在系统的首选语言中，排在最前且有翻译的若是简体中文就显示简体中文，否则显示英文。Windows 上取显示语言列表；Linux 上先取 `LANGUAGE` 列表，再取 `LC_ALL`、`LC_MESSAGES` 或 `LANG` 中的区域设置。标题栏的语言按钮可在 English、简体中文和跟随系统之间切换，立即生效，选择保存在 `settings.json` 中。GUI 启动覆盖层时会用 `--lang` 传入自己当前显示的语言，之后每次切换都会通过标准输入通知正在运行的覆盖层（`lang zh-CN`），两者因此始终一致；单独运行的覆盖层则跟随 Windows 显示语言。组件上的干员名称和采集器状态也使用同一种语言；采集器的错误信息除“已有另一个采集器在运行”、完整性级别过低和取消 UAC 授权外，按采集器原文显示。

干员名称来自 MAA 的 `battle_data.json`（[MaaAssistantArknights/MaaResource](https://github.com/MaaAssistantArknights/MaaResource)，AGPL-3.0），MAA 会随每次国服更新同步它。其中每名国服干员都有简体中文名；干员上线国际服后才有英文名，在此之前英文组件显示中文名。同名但职业不同的干员（如阿米娅的几种形态）会带上职业：阿米娅（近卫）、Amiya (Guard)。GUI 启动时会下载这个文件：先从 GitHub，失败则经 jsDelivr，再失败则从设置的自定义 HTTPS 地址（如有）。“干员名称”标签页显示当前使用的名称表，可立即更新、关闭启动时的自动更新、设置自定义地址。下载内容只有确实是这种名称表时，才会替换 GUI 保存的副本，即应用数据目录下的 `operators.json`；正在运行的覆盖层要在下次启动后才显示新名称。GUI 用 `--operators` 把第一份可用的名称表传给覆盖层：先用自己的副本，否则用程序旁的 `operators.json`。损坏的名称表（例如下载中断留下的截断文件）会被跳过，GUI 会显示警告；没有可用的名称表时，干员显示为代号，例如 `ghost`。名称表问题不会让覆盖层停止：单独运行时，它依次尝试 `--operators`、同目录下的 `operators.json`，最后显示代号。

`arknights-damage-gui`、`arknights-damage-overlay.exe`、`arknights-damage-collector.exe` 需用同一份代码构建，并与 `operators.json`（MAA `battle_data.json` 的副本）放在同一目录。构建需要 Rust 1.90+ 和 [Bun](https://bun.sh)；Linux 上还需要 Tauri 的 WebKitGTK 依赖。Windows 上的 GUI 需要 Microsoft Edge WebView2 Runtime：Windows 11 自带；Windows 10 若没有，请从 Microsoft 安装 Evergreen Runtime。在 Windows 上，以下命令会把这四个文件都生成到 `target\release`：

```powershell
cargo build --locked --release -p arknights-damage-collector -p arknights-damage-overlay
curl.exe -fsSLo target\release\operators.json https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main/resource/battle_data.json
cd gui
bun install --frozen-lockfile
bun run tauri build --no-bundle -- --locked
```

在 Linux 上用 Proton 运行游戏时，把 Linux 版 GUI 与 Windows 版覆盖层和采集器放在一起。先启动游戏：GUI 会把覆盖层启动到游戏所在的 Wine/Proton 会话中，覆盖层和采集器因此能看到游戏。此时组件要等鼠标移到游戏上才出现；记录目录若填写 Linux 绝对路径，会以 `Z:` 路径传给采集器。

在 Linux x86-64 上，`scripts/dist-linux.sh` 会生成这样一个目录：默认是 `dist/`，也可以指定目录，例如 `scripts/dist-linux.sh ~/adc-dist`。它构建 Linux 版 GUI，用 llvm-mingw 交叉编译 Windows 版覆盖层和采集器（除非 `LLVM_MINGW` 指向现成的工具链，否则会下载一次固定版本并校验 SHA-256），再放入这两个程序要加载的 `libunwind.dll` 和最新的 `operators.json`。需要 rustup、Bun、curl 和 Tauri 的 WebKitGTK 依赖。所有内容都构建完成后才会改动目标目录，并且逐个文件替换，因此从该目录启动的 GUI 可以继续运行，目录里的其他文件也会保留。

## JSONL v2

一行是一份累计快照，不是伤害事件。以 `capture_id`、`stream_id`、`round_marker` 识别同一轮：重连分配新的流编号，`round_marker` 是采集器内部分组标记，不是游戏 HUD 回合号。

| 字段 | 含义 |
| --- | --- |
| `schema_version` | 文件协议版本，当前为 `2`；版本 1 没有 `healing` 和 `board` |
| `source_layout` | 采集端使用的布局标识；不是可移植的进程地址 |
| `capture_id`、`stream_id` | 此次采集及此项客户端连接的编号 |
| `round_marker`、`frame`、`game_seconds`、`ended` | 回合分组、游戏帧号、游戏内时间、结束标记 |
| `counters_carried_forward` | 结束帧是否因计数表已消失而沿用之前同轮的有效计数 |
| `operators` | 按干员原始键索引的五项累计计数：伤害 `physical`、`arts`、`true_damage`、`elemental`，以及治疗 `healing` |
| `board` | 仅战斗中出现：`level`（游戏的关卡路径）、地图的格数 `width` 和 `height`，以及 `units`：己方每名已部署干员一项，含 `key`、`col`（从左数）、`row`（从上数）和格子高度类型 `height`（0 为地面，1 为高台）。备战期间，或干员位置未能一致读取时省略 |

对同一轮，以最后一条快照计总伤，不对各帧累计值求和。结算期间若计数表先消失，结束帧沿用同轮最后一份有效计数并标注来源；若游戏随后提供结算修正，则记录修正。无数据、权限不足、结构不匹配都不补零。首版不记录领袖榜或队友伤害。未来 Arch 采集器可用自己的实现输出同格式，不要求共享 Windows 读取逻辑。

## 验证

`cargo test --locked` 使用离线内存样本检验格式及行为，不连接游戏，不能代替真实对局中的端到端验收。
