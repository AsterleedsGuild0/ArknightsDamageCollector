# macOS 实时 DPS / HPS（复用现有副本）

[English](README.md) | 简体中文

Apple Silicon 使用共用的 Vue/Vuetify/Tauri 前端。原生 AppKit 浮窗包括伤害统计、状态和曲线。桥接程序复用已验证的本机 2.8.01 隔离客户端。Windows 与 Linux/Proton 也使用实时统计页，由 Win32 覆盖层提供数据，仍需手动启动。

## 使用

打开 **Arknights Damage Collector.app** 即可自动校验现有组件、启动游戏并连接采集器；游戏已经运行时连接同一个副本。进入卫戍协议后自动显示实时数据，无需导入记录。SDK 在原有隔离容器中复用自己的登录态，应用不复制或导出凭据。

- **暂停采集 / 继续采集**：停止或恢复读取器，保留累计伤害和治疗量；恢复后重新建立近 5 秒 DPS/HPS 采样窗口。
- **更多操作 → 显示游戏**可将现有游戏置前，保留暂停、错误和阻塞状态。
- **更多操作 → 停止统计与浮窗**会结束采集并关闭浮窗。
- **关闭统计窗口**：停止该窗口启动的读取器，保留游戏运行。
- **设置 → 浮窗**：与 Windows 共用四类组件、结果保留时间、显示字段、字体、颜色、不透明度和缩放。保存后立即应用组件设置，语言切换也立即生效；修改记录目录或更新名称后，重新启动覆盖层生效。
- 点击顶栏的**编辑浮窗**，显示已启用的伤害统计、状态和曲线浮窗；无战斗数据时明确标记为示例。拖动移动位置，滚轮调整缩放，每次变动自动保存。调整后点击**完成编辑**，恢复点击穿透。
- **设置 → 浮窗 → 吸附位置** 可为伤害统计、状态和曲线图分别选择窗口内部（默认）、左侧外部、右侧外部或自动吸附。编辑模式下也可拖过左右边缘吸附，拖回窗口内解除。选择“窗口内部”可恢复之前的窗口内位置。空间不足时会临时换边或紧凑显示。紧凑布局也放不下时才临时回到窗口内。拖回后恢复原尺寸，不改变设置中的缩放比例。
- 点击顶栏的**更多操作 → 仅恢复位置**，伤害统计、状态和曲线图会解除吸附，回到游戏窗口内的默认坐标。缩放、样式和显示选项保持不变。
- 在“设置 → 浮窗”点击**恢复浮窗默认配置**，可重置该页的全部设置，包括保留时长、四个组件的开关、位置、缩放、样式和显示内容。提示出现时可以点击“撤销”。两项操作均自动保存，覆盖层运行时立即生效。语言、记录目录和干员名称设置不受影响。

布局更新使用与上游一致的修订号和字段合并规则：保存表单时保留未修改的位置与缩放；拖动只回报实际变化的坐标，滚轮只回报缩放。迟到的旧布局事件不能覆盖较新的表单修改，上一进程的布局事件也不会影响重启后的覆盖层。

回合之间，原生统计浮窗保留最后观测到的滚动 DPS/HPS，并标注**上场结果**，与 Windows 的保留行为一致；等待期间不追加曲线采样。共用实时表格保留累计值和本场平均值，其近期速率在非采集状态下显示不可用。下一场开战才重置上场结果；保留时间设为非零时，可提前隐藏统计浮窗。两个平台均需要至少一个游戏秒的已观测样本才显示近期速率。

浮窗跟随游戏窗口，正常模式仅在游戏位于前台时显示，不主动切换焦点。曲线支持 DPS、HPS、累计伤害，按干员或总计分组，时间范围为 10–600 个游戏秒；未知速率显示断点。原生字体绘制和编辑栏外观与 Win32 有差异，共用设置与统计口径一致。

目前 2.8.01 版 Mac 数据源只能判断地图阵营和干员编号，无法确认每个已部署干员的卡牌归属。即使编号与统计行匹配，桥接程序也会隐藏未经核实的头顶标签。统计浮窗、曲线和 Windows 标签不受影响。位置数据不会写入 macOS JSONL。

伤害、治疗和战斗时钟先单独校验，再读取可选的棋盘位置。读取位置时若战斗状态变化，只舍弃位置，保留此前已经校验的统计帧，避免标签读取失败导致整帧伤害丢失。

实时界面通过原生桥接和 Tauri Channel 接收采集器输出，不读取保存的记录文件。旧 AppKit 应用作为备用保留；同一时间只允许一个统计应用采集。

启动流程不创建、重签或更新游戏副本，不安装服务、登录项或定时任务，不需要管理员命令。组件缺失、签名或版本不匹配时明确停止，不自动修复客户端。此版本只覆盖已有可用副本的机器，尚不是面向任意新用户的安装器。性能诊断按本次范围暂停，不能将此版本称为已修复游戏卡顿。

## 隔离范围

既有客户端位于 `~/Library/Application Support/ArknightsDamageCollector/Game/ArknightsDamage.app`，隔离容器标识为 `local.arknights.damageprobe.catalyst.20261207`。它继续使用现有的只读资源共享配置。GUI 正常启动不改动客户端可执行文件或签名，不重新下载完整资源。

这个客户端是经过修改的游戏副本，不是官方应用。`Preparation.swift`（保留在仓库中，不编入应用）从本机已安装的官方 iOS 客户端制作它：复制应用包，但不含加密的主可执行文件（`Arknights`）、`_CodeSignature`、`SC_Info`、描述文件和插件；修改包标识；调整框架二进制使其能在 macOS 上运行；加入本项目自己的启动器（`GameLauncher.m`、`GameWindowLayout.m`）和资源库（`ResourceView.c`）；再用应用沙盒和 `get-task-allow` 权限做 ad-hoc 签名。读取器正是凭最后这项权限读取副本的内存。修改并重签客户端副本比只读进程更进一步，可能违反游戏用户协议；官方应用及其容器只被读取。本仓库不包含任何游戏文件。

启动时验证文件哈希、客户端标识、版本及签名，只连接精确路径对应的进程。构建不包含 `Preparation.swift`、`GameLauncher.m`、`GameWindowLayout.m` 或 `ResourceView.c`。默认直接从源码编译统计采集器，仅按 `macos/entitlements/collector.plist` 授予 `com.apple.security.cs.debugger` 权限并在包内清单记录指纹；仅在显式提供 `DPS_EXISTING_RESOURCES` 时，才会先校验该目录中的既有采集器与清单再用相同权限重编。构建不会改动已安装的旧采集器或客户端。只读访问不可用时，采集器以代码 66 退出。

## 统计口径

平均 DPS/HPS = 累计伤害/治疗量 ÷ **游戏内战斗时间**，不是现实经过时间或干员部署时间。近期速率保留距当前五个游戏秒之前最近的已观测基线，与上游窗口口径一致；暂停、断线、延迟或样本不足时留空。治疗不计入 DPS，只有治疗、没有伤害的干员也会显示。缺失治疗字段时显示不可用，不补零；汇总近期 HPS 需要每名显示干员都有已观测基线。重复干员按角色键合计。macOS 数据源无法确认干员归属，统计表和曲线图会标明**归属未验证**，累计值可能包含队友数据。治疗量沿用客户端计数，过量治疗是否计入尚未验证。

每 500 毫秒采样一次，区分备战与实战；观测到新战斗后，先清空上一场展示，再等待第一笔伤害或治疗。不累加累计快照，不将缺失数据补零。时钟、战斗对象或计数重置建立新分组；“第 N 组”是采集分组，不是游戏回合编号。未观测到结束标记时，离开回合保留“上次观测”；确实收到结束标记才显示“已结束”。结算表消失时沿用计数会单独标注，不能保证每次都抓到最终结算。

统计名单变化时，团队速率和新干员速率在可比较的计数连续满 1 个游戏秒后恢复，已有干员保留各自的窗口。缺失治疗值只会中断相关的治疗速率。

界面区分等待战斗、实时采集、游戏计时未推进、数据延迟和连接错误。记录写入在后台执行，界面仅处理有界统计与渲染。记录位于 `~/Library/Application Support/ArknightsDamageCollector/Captures`，含治疗字段时使用 JSONL v2，否则使用 v1，权限为 0600，详见[格式说明](../README.zh-CN.md#jsonl-v1v2macos-统计)。每次连接使用新 `capture_id`；同一窗口恢复采集时可以延续当前统计分组。跨文件不能相加累计快照。最多保留 50 组内存摘要，表格显示最新一组。

## 编译与验证

从源码编译共用前端和 macOS DMG 需要 Apple Silicon Mac、Xcode Command Line Tools、Rust 1.90+、Bun 1.4+（用于读取当前远程锁文件），不再依赖本机预装的旧版应用：

```sh
bash scripts/dist-macos.sh
bash macos/build-tauri.sh
cargo test --locked -p arknights-damage-overlay -p arknights-damage-gui
cargo clippy --locked -p arknights-damage-overlay -p arknights-damage-gui --all-targets -- -D warnings
bash macos/bridge-tests/run.sh
bash macos/overlay-tests/run.sh
```

`scripts/dist-macos.sh` 会在 `dist/` 生成自包含的 Apple Silicon DMG（`ArknightsDamageCollector-<sha12>-macos-arm64.dmg`）：`arknights-damage-gui`、`NativeBridge`、`DamageCollector` 均位于 `Contents/MacOS/`，静态运行数据、最新 MAA `operators.json` 以及 `LICENSE`、`THIRD-PARTY-NOTICES.txt`、`THIRD-PARTY-LICENSES.txt`、`MAA-OPERATORS-LICENSE.txt` 均位于 `Contents/Resources/`。仅 `DamageCollector` 持有 `macos/entitlements/collector.plist` 中的 `com.apple.security.cs.debugger`，`NativeBridge` 和外层 `.app` 不带多余权限。打包完成后，`scripts/verify-macos-dmg.sh` 会以只读方式挂载 DMG，核验架构、严格签名、权限位（`0644`/`0755`）、开源协议与 `--check-package`。

`bash macos/build-tauri.sh` 用于本地开发迭代，输出 `target/release/bundle/macos/Arknights Damage Collector.app`，不会覆盖安装已有应用。构建期“检查本机客户端”和“锁定特定启动器哈希”是两件不同的事，按需区分如下：

- **默认构建**（不设置 `ADC_CHECK_EXISTING` 也不设置 `DPS_EXISTING_RESOURCES`）：生成的 `existing-runtime.json` 不包含 `launcherSHA256`，构建期只执行 `--check-package`。运行时仍会校验客户端路径、包标识、版本 `2.8.01`、`global-metadata.dat` 摘要、深度代码签名以及 `DamageCollector` 摘要与签名，但不会锁定某一份特定的 `Arknights` 启动器二进制哈希。
- **仅开启本机检查（`ADC_CHECK_EXISTING=1`）**：在构建期额外执行 `--check-existing` 校验本机既有客户端副本，但不会向 `existing-runtime.json` 写入 `launcherSHA256`。
- **来源清单含 `launcherSHA256`（`DPS_EXISTING_RESOURCES=<目录>`）**：校验来源目录中的 `existing-runtime.json` 与采集器、执行 `--check-existing`，仅当来源清单本身已带有非空 `launcherSHA256` 时才会沿用写入新清单（从而在运行时一并锁定该启动器二进制）。
- **来源清单不含 `launcherSHA256`（`DPS_EXISTING_RESOURCES=<目录>`）**：同样校验来源清单与采集器并执行 `--check-existing`，但不会额外写入或锁定启动器哈希。

普通用户打开构建好的 `.app` 即可，启动时不需要开发工具。自签名预览 DMG 的验收结果不能替代最终正式签名/公证 DMG 的真机验收，最终分发件需按其自身的最终 SHA-256 单独核验。

重复构建 Tauri 应用时，保留同一可信检出目录、`gui/node_modules`、`macos/build/tauri` 和 Cargo 构建目录。若设置了 `CARGO_TARGET_DIR`，`.app` 会生成在该目录的 `release/bundle/macos/` 下。类型检查和 ESLint 每次都会运行并复用本地缓存。只有 Swift 源码、编译参数、工具链、SDK 和已签名的桥接程序内容都匹配时，才会复用桥接程序。内容相同的前端产物和未变的运行资源目录会保留原时间戳。在全新检出目录执行 `cargo test --locked -p arknights-damage-gui` 前，请先运行 `bash macos/prepare-tauri.sh --native-only`（或 `bash scripts/dist-macos.sh` / `bash macos/build-tauri.sh`），因为 `tauri.macos.conf.json` 要求 `macos/build/tauri/MacOSRuntime/` 目录存在。

命中缓存也不会跳过验证。Tauri 在更新运行资源目录前和应用签名后，都会验证组件签名并执行 `--check-package`（设置了 `DPS_EXISTING_RESOURCES` 或 `ADC_CHECK_EXISTING=1` 时还会额外执行 `--check-existing`）。

用 `time bash macos/build-tauri.sh` 查看总耗时。`[package]` 日志中的 Tauri 构建耗时已包含原生资源准备、前端构建和 Cargo 编译（见 Cargo 的 `Finished` 行），不要重复相加。应用打包、签名和最终校验单独计时。

`tauri.macos.conf.json` 只为 macOS 包加入原生桥接和统计采集器。Windows/Linux 使用现有打包方式，启动时由 GUI 传入 `--live`。开发调试时先运行 `bash macos/prepare-tauri.sh --native-only`，再执行 `cd gui && bun run tauri dev`。

旧 AppKit 应用仍可通过 `bash macos/build.sh` 编译，原模型和界面检查仍可使用 `ArknightsDPS --self-test` 与 `bash macos/ui-tests/run.sh`。 AppKit 界面跟随系统语言显示中文或英文，与 Tauri 共用当前版本的只读采集器构建和清单校验。构建时拒绝通过 `DPS_EXISTING_COLLECTOR` 指定独立二进制文件。请使用 `DPS_EXISTING_RESOURCES` 指定已校验的运行时目录。

使用上述命令验证桥接、结算修正、采样间隔、原生浮窗和退出流程。运行 `cd gui && bun test tests` 可检查平台启动策略、历史状态、排序、保留设置和诊断文案。所有自动化测试使用模拟数据或测试进程。

Windows 的实时页会在启动后自动订阅数据，点击启动才运行覆盖层。暂停显示期间仍会记录 JSONL。跨平台编译和模拟 IPC 测试无法验证 Windows/WebView2 的实际渲染与进程行为。下文实战记录对应当时的构建。

此前的原生组件版本已安装，共用设置、重启保留、编辑预览、拖动和滚轮缩放已经实测。随后于 2026-12-11 使用 rebase 后的构建进行真实战斗，在 41.13 个游戏秒观测到 4,190 伤害和 1,276 治疗；未抓到结束标记，且该轮三张截图均在战后拍摄，不能证明数值持续变化。之后修正的战后速率保留逻辑已通过源码测试及桥接构建，尚未替换正在运行的桥接程序。原生曲线和头顶标签，仍需单独完成实战验收。

2026-12-10/11 卫戍协议实战已保存共用前端同一组的两张原始截图：伤害从游戏时间 40.33 秒的 4,790.31 增至 59.30 秒的 5,855.12，平均 DPS 从 118.77 变为 98.74，近 5 秒 DPS 从 413.14 变为 17.18，显示值均与对应有效快照一致。第一组包含 41 条快照；第二组从 522.96 开始，未叠加上一组，42 条快照的最后观测值为 25,343.34。两组均未收到结束标记，因此不是最终结算值。部署由人工协助，随后在后台持续采集。本轮实战覆盖摆渡人物理伤害及角峰的零伤害行，其他伤害类型仍待实战覆盖。

模型和界面测试使用合成数据及测试自己的临时进程，不启动游戏。此前 AppKit 版本在 2026-12-09 的本机实战已观测两组连续变化的伤害和实时 GUI：最后读数分别为 20,185.39 和 24,812.71，第二组从 492.96 开始，未叠加上一组。未观测到结束标记，因此不将最后读数宣称为最终结算。启动、登录态复用、暂停/恢复、显示游戏保持暂停、退出时仅停止读取器均已实测。该 AppKit 安装包另采到一组实战数据，最后读数 25,198.01，共计三组、179 条有效快照，并验证战斗中暂停及恢复连接。此前实战覆盖摆渡人的物理伤害；多干员和其他伤害类型的模型测试不能代替对应实战覆盖。

实测主机为 Apple Silicon、macOS 26.5；部署目标 macOS 13。其他系统、新用户安装、其他游戏版本、公众分发签名与公证尚未验证。干员名称和许可见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。
