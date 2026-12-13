# macOS DPS 记录查看器

[English](README.md) | 简体中文

独立的 Apple Silicon 应用，用于打开项目现有的 JSONL v1 伤害记录，显示分组、干员伤害类型和平均 DPS。它只读取用户选择的本地文件，不连接游戏进程，不包含客户端准备、资源共享或重签名模块。

## 使用

打开 **Arknights DPS Viewer.app**，点击“打开 JSONL 记录…”，选择已有记录。下拉菜单可切换记录组；默认显示文件中最后出现的组。预编译应用无需 Python、Rust、Xcode、管理员权限或游戏资源下载。当前产物是本机签名测试版，未完成 Developer ID 签名、公证和其他 Mac 的分发验证。

每组使用 `(capture_id, stream_id, round_marker)` 识别，展示该组最后一条累计快照，不对各行伤害求和。平均 DPS 使用游戏战斗时间，不能解释成干员在场期间 DPS。未出现 `ended: true` 的组明确标注“最后观测”，不宣称是最终结算。结束时沿用计数的记录保留来源标记。缺少计数或战斗时间为零时，相应指标显示“—”。

导入在后台执行，支持 Windows 和 macOS 的 JSONL v1 布局标识。文件上限 64 MiB，单行 64 KiB，最多 1000 组。损坏、未写完、未知版本或同组时钟倒退的文件会被拒绝；导入失败时保留上一份记录并明确提示。正在写入的文件请在写完后重新打开。本工具不自动跟随新记录，也不提供逐击事件。

## 构建与验证

开发环境需要 Apple Silicon Mac 和 Xcode Command Line Tools。从仓库根目录运行：

```sh
bash macos/viewer/build.sh
```

输出目录为 `macos/build/viewer/`，包含应用和 `Arknights-DPS-Viewer-macos.zip`。可通过 `DPS_VIEWER_OUTPUT_DIR` 更改输出目录。构建只编译查看器及共享的伤害模型，完成应用本地签名、签名验证和离线导入测试。构建产物不提交到仓库。

```sh
"macos/build/viewer/Arknights DPS Viewer.app/Contents/MacOS/DPSViewer" --self-test
"macos/build/viewer/Arknights DPS Viewer.app/Contents/MacOS/DPSViewer" --inspect /absolute/path/capture.jsonl
```

2026-12-09 本机验证：28 项离线断言通过，覆盖累计快照、分组、结算修正、完整末行、跨块长行、损坏文件、大小限制、取消导入和 FIFO 拒绝。通过应用文件选择器导入本次已有的 24 条记录，显示摆渡人伤害 8529.65、平均 DPS 245.58、战斗时间 34.73 秒，与文件核算一致；该记录没有结束标记。

部署目标为 macOS 13，已测试主机为 Apple Silicon、macOS 26.5。较旧系统及其他机器尚未验证。Windows 源码与 Cargo 配置未改动；未在本机运行 Windows 构建或实战验证。

干员名称随应用打包，来源与许可见 [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt)。用户记录不随安装包分发。
