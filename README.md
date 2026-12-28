# Garrison Protocol Damage Collector

English | [简体中文](README.zh-CN.md)

The Apple Silicon [macOS real-time DPS/HPS app](macos/README.md) reuses an existing verified client (a modified, locally re-signed copy of the game, described there), with the shared Tauri frontend and widget settings, automatic startup, and native damage, status and chart windows. Operator labels require verified local ownership, which the current Mac source cannot establish.

A standalone Windows x64 Rust console program. It reads only the cumulative damage and healing of each operator in the Garrison Protocol (卫戍协议) mode from the official Arknights PC client, and during battles the tiles your deployed operators stand on. The first supported target is the battle layout of PC client `2.8.01`.

## Running

Requires Rust 1.90+ and the Windows x64 MSVC toolchain. Start it manually once; it waits for the game and for a battle to begin. Press Ctrl+C to stop.

The collector exits with an error if it runs below medium integrity, because such a process cannot find a game started as administrator and would otherwise wait for it forever. Its program file may carry a Low integrity label, usually inherited from its folder (`icacls <folder>` lists `Mandatory Label\Low Mandatory Level`): move the programs to another folder, or set the label back with `icacls <folder> /setintegritylevel (OI)(CI)Medium`. Or whatever started it runs at low integrity, such as a sandbox: start it from a normal terminal or Explorer instead.

```powershell
cargo run --release --locked
cargo run --release --locked -- --output-dir ./captures
```

By default, the collector can ask for UAC consent only when its standard input, output, and error are all attached to a terminal. If any of those streams is not attached to a terminal, access denial produces an error and a nonzero exit status instead of a prompt. Redirecting one stream to another does not necessarily detach it from the terminal: for example, `2>&1` in `cmd.exe` can leave standard error attached. Use `--no-uac` to prevent a prompt even in a terminal, including for unattended jobs that inherit terminal handles. Use `--allow-uac` to allow a prompt even without a terminal. The two options cannot be combined.

The collector always tries with its current privileges first. It can ask Windows for consent only if it is not already elevated and opening a read-only handle to the verified official client fails at `open_read_handle` with `os error 5`. It asks at most once per run. If you cancel, the collector reports an error and exits without retrying. If you approve, only the read-only worker runs elevated; the main process still writes the JSONL.

Exiting the main process disconnects the child's data channel.

The standalone collector archives to `%LOCALAPPDATA%\ArknightsDamageCollector\captures` unless you specify `--output-dir`. Use `--sample-hz 50` to set the target sampling rate (1–100 Hz). Ctrl+C flushes the last batch. The GUI and standalone overlay instead start with recording **off** unless enabled in their settings.

The collector attaches only to a process named `Arknights.exe` whose program file is on a local drive, is an x64 program, and carries a valid Authenticode signature that names Hypergryph as its publisher. It passes over any other process of that name with a message and keeps waiting; such a process blocks collection until it exits.

## GUI and overlay

On Windows and Linux/Proton the Live data page subscribes on launch. Choose **Start overlay and statistics** to run the overlay. The GUI passes `--live` to receive damage, healing, DPS/HPS and placement updates. Pause display freezes the view while the collector keeps recording. Resume catches up to the latest observation. If reading fails or the collector goes silent for more than three seconds during live collection, the overlay keeps the totals, hides recent rates and labels, and shows a delay. Rates need a fresh baseline after recovery. The chart scales to the available samples. Its header shows the maximum time window. Choose **More actions → Stop statistics and overlay** to end recording. On macOS the app connects automatically and Pause collection stops the reader.

Recent DPS and HPS use a rolling window of about five game seconds. When a new operator first appears in the counters, team rates and that operator's rates resume after one continuous game second. Other operators keep their own windows.

On macOS, the Live page hides the board count because it cannot currently verify which deployed operators belong to you. Windows and Linux/Proton show **Board · —** when the count is unknown. Damage and healing statistics do not depend on the board count.

History keeps each group's last received totals, including a correction delivered in the same batch as the next group. **Last observed** means that no end marker was received. The totals may be partial. Carried totals stay labelled separately and never supply a rate baseline.

Per-operator charts list all contributors in internal ID order, not by rank. Damage and healing lines keep their own colors across waves, even if an operator leaves and returns. Stopping and restarting collection resets the colors. Extra lines get new colors when the palette runs out. The overlay reduces the legend font for long lists.

In **Settings → Overlay**, select DPS or HPS in the chart settings to change its width, solid or dashed stroke, smooth curves or straight segments, and palette. Saved styles apply to the overlay and to live and history charts. Damage uses the DPS style. Totals use the first color of each palette.

DPS starts on the left with solid lines and HPS on the right with dashed lines. **Swap axes** moves each axis and its operator legend together. A single metric stays on its assigned side. In narrow layouts, the legends sit below the plot on their respective sides.

A gap longer than three game seconds resets the recent-rate baseline. Retain the previous result for 1 to 3600 seconds or set 0 to keep it until the next battle.

When you start the overlay on its own, its collector runs in the background with no terminal input or output, even if you launched the overlay from a terminal. Pass `--allow-uac` to the overlay if you want the collector to be able to ask for consent.

`arknights-damage-gui` is a settings window and launcher. Live data and Settings share a toolbar. Choose **Start overlay and statistics** to launch `arknights-damage-overlay.exe` with the saved settings. The overlay starts the collector and shows the battle in widgets over the game window (below). The GUI always starts the collector with `--allow-uac`, so when Windows denies the read handle, for example because the game runs as administrator, the collector asks once for UAC consent to start its read-only worker. If the collector exits, for example because another collector is already running or the UAC prompt was cancelled, the overlay exits too and the GUI shows why. Choose **Start overlay and statistics** to retry. Confirming the stop or closing the GUI ends the overlay and the collector and returns once both are gone. If the GUI ends abnormally, Windows ends them with it; under Proton they stop when the game closes, and the next Start ends them first. Overlays and collectors started outside the GUI are never stopped. On Windows the widgets stay visible when the game loses focus, as long as the game window is on screen and not minimized. Normal windows in front of the game cover the corresponding parts of the widgets. Under Proton, outside edit mode, the widgets show only while the game is active. The widgets keep your last totals through preparation, events and spectating. Operator labels disappear when you stop fighting. Your next battle clears the totals. Set an earlier timeout in **Settings → Overlay**. Settings has three tabs for Overlay (widgets and result retention), Capture (an absolute capture directory), and Operator names (below). Settings are saved as `settings.json` in the app config directory. Only one GUI runs at a time: starting it again brings the open window forward instead. Wayland compositors may refuse it the focus; the window then only asks for attention.

Each widget is a click-through window of its own. The damage meter lists each operator's damage, damage and healing per second over the last 5 seconds of game time, and share of the round's damage, with a bar for the share. The status line shows the collector's status. The chart draws damage per second, healing per second, or cumulative damage over the last 10 to 600 seconds, one line per operator or one for all of them. During battles, a label centered over each of your deployed operators shows one selected figure per line: Damage, DPS, HPS or Share in the first column, with the numbers lined up at the left of the second. The game table the collector reads is keyed by operator, so if you deploy two copies of the same operator, both labels show their combined figures. In **Settings → Overlay**, each widget has its own switch. Select its name to adjust common controls, or expand **More styles** for individual fields, colors and fonts. **Save** applies the settings to a running overlay at once. To move the meter, status line or chart, choose **Edit overlay** on the toolbar while the overlay runs. Select **Done editing** to restore click-through. In edit mode, each enabled one shows with a border and its name, using a made-up battle if there is no real one. Drag a widget to move it, or turn the mouse wheel over it to scale it. On Windows the widget follows the pointer; under Wine on Linux it stays put while a click-through copy follows the pointer, then moves to the copy's position when you release the button. The GUI saves each move. Positions are fractions of the game window, so the widgets follow it when it is resized.

On Windows and Linux/Proton, **Settings → Overlay** has three independent rates: battle statistics (`sampleHz`, default 20 Hz), camera checks (`cameraHz`, default 60 Hz) and drawing (`refreshHz`, default 25 Hz). All accept 1–100 Hz and apply on Save, including during elevated collection. These are target rates. Higher rates cost more CPU. Turning off operator labels stops camera checks without affecting statistics. Raising the camera rate alone does not increase the frame rate of the widgets or the number of statistics records. The overlay and GUI receive statistics through local pipes, not files. Repeated identical ticks do not interrupt DPS/HPS.

Enable `recordCaptures` on the same tab to archive changed snapshots. The switch takes effect at the sampling thread’s next boundary between observations, not when the GUI displays them. Queued observations keep the setting they were sampled with. If Stop reports a write failure, the last batch may be missing even when the live figures were visible. The collector buffers complete JSONL lines in memory (up to 32 MiB) and writes a batch at settlement, a group change, leaving the mode or game, normal Stop, disabling recording, or when the buffer fills. A file is created only for the first nonempty batch. A crash or forced termination can lose the unwritten batch. File readers such as Quickshell see batches, not the real-time stream.

Operator labels follow the camera when you open or close operator details or switch arena views. At each redraw, the overlay reads the latest verified camera for the current formation directly from shared memory. Camera updates do not queue behind statistics or archive writes. Off-screen tiles have no label. This uses the [Arknights-Tile-Pos](https://github.com/yuanyan3060/Arknights-Tile-Pos) tile model (MIT) on season 3 garrison protocol maps in windows at least as wide as 16:9.

If camera data is stale or the local view cannot be verified, labels are hidden. When the local view is verified but its camera is unavailable, labels use a fixed view only when all your deployed operators are in one calibrated area: rows 28–35 or rows 1–4 (columns 38–44) for your own board, or rows 13–20 or rows 23–26 (columns 19–35) for a shared arena. These fits assume the normal board or arena panorama and can be off in other views. Update the collector and overlay together.

Started on its own, the overlay reads the same configuration from `--config <file>`, a JSON file holding the `overlay` object of `settings.json`; on standard input it takes `config <json>` and `edit on` or `edit off`, and it reports each move on standard output as a `layout` line.

**Outside docking (Windows, macOS and Linux/Proton).** In Settings → Overlay, select the meter, status line or chart. Docking defaults to **Inside game window**. Choose the left, right or automatic side, then save. In edit mode you can also drag the pointer past either side to dock, drag vertically to adjust the height or drag back inside to undock. The widgets stack without overlapping on each side. Auto prefers the wider margin on the game's display. When space runs out, widgets try the other side. If neither margin fits the full layout, the meter stacks its values and the chart moves its legend below the plot. Widgets that still do not fit temporarily return to their saved inside positions. Selecting **Inside game window** restores that position. Operator labels stay on the board.

**More actions → Reset positions only** undocks the meter, status line and chart and returns them to their original positions inside the game window. Scale, styling and visibility settings stay unchanged.

In Settings → Overlay, **Restore overlay defaults** resets all settings on that tab, including retention, visibility, positions, scales, styles and displayed fields. Choose **Undo** in the notification to revert the reset. Both actions save automatically and apply to a running overlay immediately. Language, capture directory and operator name settings stay unchanged.

When the overlay exits with an error, both pages offer **Copy troubleshooting info**, even if there is no error message. The report includes the program version, the expected collector path, the program the GUI started and its arguments, the exit code, and the error as shown. It asks a local AI agent to investigate. If the cause remains unclear or the evidence points elsewhere, it asks for an issue draft with personal paths removed and no capture files attached. The report contains full paths and launch arguments; with clipboard sync enabled, the text can sync to other devices.

The GUI and the overlay are in English or Simplified Chinese. By default they follow the system language: Simplified Chinese if it comes first among the system's preferred languages that have a translation, English otherwise. On Windows these are the display languages; on Linux, the `LANGUAGE` list followed by the locale from `LC_ALL`, `LC_MESSAGES` or `LANG`. **More actions → Language** switches at once between English, Simplified Chinese, and the system language, and the choice is saved in `settings.json`. The GUI starts the overlay with `--lang` set to the language it shows and sends a running overlay every later change on its standard input (`lang zh-CN`), so both always match; an overlay started on its own follows the Windows display language. The widgets show operator names and the collector's status in the same language; collector errors other than "another collector is already running", running below medium integrity, and a cancelled UAC prompt appear as the collector writes them.

Operator names come from MAA's `battle_data.json` ([MaaAssistantArknights/MaaResource](https://github.com/MaaAssistantArknights/MaaResource), AGPL-3.0), which MAA updates with each CN game update. It names every CN operator in Simplified Chinese and, once the operator is on the global server, in English; until then the English widgets show the Chinese name. Operators that share a name across classes, such as Amiya's forms, show their class: 阿米娅（近卫）, Amiya (Guard). When the GUI starts, it downloads the file: from GitHub, else through jsDelivr, else from the custom HTTPS URL, if one is set. The Operator names tab shows the table in use, updates it on demand, turns the update at startup off, and sets the custom URL. A download replaces the GUI's copy, `operators.json` in the app data directory, only if it is such a table; a running overlay shows new names after its next start. The GUI passes the first usable table to the overlay with `--operators`: its own copy, else `operators.json` next to the programs. A damaged table, such as a truncated file, is passed over, and the GUI shows a warning; without a usable table, operators show their codenames, such as `ghost`. The names never stop the overlay: started on its own, it tries `--operators`, then `operators.json` next to it, then codenames. Neither program reads a table over 8 MiB, and both skip a name longer than 64 characters.

Keep the same build of `arknights-damage-gui`, `arknights-damage-overlay.exe`, and `arknights-damage-collector.exe` in one folder with `operators.json` (a copy of MAA's `battle_data.json`). Building needs Rust 1.90+ and [Bun](https://bun.sh) 1.4+ for the checked-in lockfile. Linux also needs the Tauri WebKitGTK prerequisites. On Windows the GUI needs the Microsoft Edge WebView2 Runtime, which Windows 11 includes; on Windows 10 install the Evergreen Runtime from Microsoft if it is missing.

On Windows x64 with the MSVC toolchain, run `pwsh -File scripts/dist-windows.ps1` from the checkout to package. It builds the current checkout with locked dependencies and writes an unsigned portable ZIP to `dist/windows-x64/` (or the directory passed to `-OutputDirectory`). Extract the whole ZIP before starting the GUI. It includes the three executables, this project's license and third-party notices, the licenses of the dependencies built into the programs (`THIRD-PARTY-LICENSES.txt`), the MAA names table and its license, build information, and SHA-256 checksums. The script downloads the table and license from MAA unless `-OperatorNamesDirectory` points to a directory containing existing copies named `operators.json` and `MAA-OPERATORS-LICENSE.txt`. The script does not start the programs.

For repeat builds, reuse the same checkout, `gui/node_modules`, and Cargo target directory (`target/` by default). Cargo and Bun check their inputs each time, rebuilding or installing what changed. The script also respects `CARGO_HOME`, `CARGO_TARGET_DIR`, and `BUN_INSTALL_CACHE_DIR` if already configured. It packages the checked-out code without fetching or switching branches and marks a checkout with uncommitted changes as `dirty` in the archive name.

On Linux with Proton, run the Linux build of the GUI next to the Windows builds of the overlay and collector. Start the game first: the GUI starts the overlay inside the game's Wine/Proton session, so the overlay and collector see the game. It joins the session of the one `Arknights.exe` process that runs as your user, and ignores other users' processes. There the widgets appear once the pointer is over the game, and an absolute Linux capture directory is passed to the collector as a `Z:` path.

`scripts/dist-linux.sh` builds that folder on Linux x86-64, including WSL2 Ubuntu for build-only verification. It writes to `dist/` by default or to a directory such as `~/adc-dist`. It builds the Linux GUI and cross-compiles the overlay and collector for Windows with llvm-mingw, which it downloads once (a pinned, checksummed release) unless `LLVM_MINGW` points to one. It adds `libunwind.dll`, which those two programs load, a fresh `operators.json` with MAA's license (`MAA-OPERATORS-LICENSE.txt`), this project's license and third-party notices, the licenses of the dependencies built into the programs (`THIRD-PARTY-LICENSES.txt`), and llvm-mingw's license (`LLVM-MINGW-LICENSE.txt`), which covers `libunwind.dll`. It needs rustup, Bun, curl and the [Tauri WebKitGTK prerequisites](https://v2.tauri.app/start/prerequisites/#linux). Reuse the same checkout, `gui/node_modules`, and Cargo target directory to keep incremental builds; `CARGO_TARGET_DIR` can point to a persistent Linux build directory. The output folder changes only after everything is built, one file at a time, so a GUI started from it keeps running and other files there stay.

## GitHub Actions packages

The **Package** workflow builds and verifies the Windows x64 ZIP, Linux x64/Proton `.tar.gz`, and macOS Apple Silicon (`arm64`) `.dmg` purely from source on GitHub-hosted runners. Download them from the workflow run after a push to `main`, a tag push or a manual run. Pull requests run the same builds and tests without uploading artifacts, touching signing secrets, or publishing releases.

Only pushes of tags matching `vX.Y.Z` (release) or `preX.Y.Z` (pre-release) in full publish packages. Each version component must be numeric. For example, `v1.2.3` and `pre1.2.3` publish, but `dev1.2.3`, `adc-pre1.2.3` and `v1.2.3-rc1` only produce artifacts. All three platforms must pass verification before publication. Releases include `SHA256SUMS.txt` for all three archives.

When Apple Developer ID and App Store Connect API Key secrets are configured in the protected `macos-release` GitHub environment, tag releases automatically re-sign inside-out with Hardened Runtime, notarize and staple both the `.app` and `.dmg` (running only static checks in the credentialed job), re-verify the notarized DMG with `NativeBridge --check-package` in a separate credential-free job, and verify its SHA-256 digest before publication. Without those secrets, tag releases still publish the ad-hoc signed macOS arm64 preview DMG with first-launch Gatekeeper instructions in the release notes.

To build and verify the macOS DMG locally on Apple Silicon:

```sh
bash scripts/dist-macos.sh
```

## JSONL v5 (Windows and Linux/Proton)

Each line is a cumulative snapshot, not a damage event. Group by `capture_id`, `stream_id` and `round_marker`. A new client attachment gets a new stream ID. The marker is not the HUD round: ordinary combat and joint defense in one HUD round are separate, as are restarts, backward clocks and resets of the live counter table.

The collector waits through preparation and battle preload. It starts a group only in active combat with your view and an exclusively assigned battle side. Spectating, a pause or an ambiguous side suspends recording and hides operator labels. When you switch back, recording resumes even if the overlay's retention timer has expired.

**Estimated** means that the current view is yours but the cumulative table may include another player's counts. The game groups by operator, not by player. Joining or reconnecting to a nonempty table, switching back or missing samples can cause this. A verified empty table in your battle establishes a clean baseline; a missing table does not. Even continuous polling cannot detect every switch between samples. For confirmed totals only, use the last `estimated: false` snapshot in a group, if any; it may be partial.

In ordinary combat the local completion flag can end your battle before other players finish. Joint defense and Boss battles use the shared battle state's completion or end transition, not the previous ordinary battle's flag. A hidden Boss uses the same rules if the client reports a Boss battle. A result can be partial and need not have `ended: true`. Use the collector and overlay from the same release.

| Field | Meaning |
| --- | --- |
| `schema_version` | `5`; v4 lacked `local_seat`, `instances`, and `board.units` identity fields (`card_uid`, `player_index`); v3 also lacked `board.camera`, v2 also lacked `sequence` and `estimated`, v1 also lacked `healing` and `board` |
| `source_layout` | Layout identifier used by the collector; not a portable process address |
| `capture_id`, `stream_id` | ID of this capture session and of this client connection |
| `sequence` | Increasing observation number within the stream, shared with overlay status events. A view switch detected after reading counters gets its own number. Do not calculate rates across gaps. |
| `estimated` | `true` if ownership of the cumulative counters is uncertain; applies to damage, healing and derived rates |
| `round_marker`, `frame`, `game_seconds`, `ended` | Round grouping, game frame number, in-game time, end flag |
| `counters_carried_forward` | `true` when settlement reuses the last valid counters from the same round. Keep these totals, but do not use them to calculate DPS or HPS, even as a baseline for a later correction. |
| `local_seat` | Optional positive seat index of the local player when verified, used to distinguish local `player_index` entries from other players |
| `operators` | The local player's five cumulative counters, keyed by the operator's raw key: the damage `physical`, `arts`, `true_damage` and `elemental`, and `healing`. Never empty: a collector writes no line while it has no local counters, even if `instances` has rows for other seats. When only the local table is gone at settlement, it carries the last one forward next to the newer `instances`. |
| `instances` | Optional array of per-instance cumulative records (`key`, `card_uid`, `player_index`, plus the same five cumulative counters), uniquely keyed by `(player_index, card_uid)`. Omitted by the built-in read-only collector; when supplied by an external collector process (`--collector <exe>`), operator labels resolve duplicate copies and seats per instance. If the array is nonempty, a `board.units` entry with both `player_index` and `card_uid` but no matching record has no label; send explicit zeros to show it as 0. An entry of yours that lacks either field shows the operator's combined figures instead |
| `board` | During battles: `level` (the game's level path), `width` and `height` of the map in tiles, and `units`, one entry per deployed operator with its `key`, `col` (from the left), `row` (from the top), tile `height` type (0 ground, 1 high ground), and optional `card_uid` and `player_index`. An external collector can include other seats' operators with their `player_index`; only entries whose seat equals `local_seat`, or without one, count as yours. Absent at settlement or when deployment could not be verified consistently |
| `board.camera` | Optional world-space `position` [x, y, z], Unity quaternion `rotation` [x, y, z, w] and `vertical_fov` in degrees. The standalone collector includes this when verified. In overlay sessions the built-in collector uses a separate live camera channel and omits this field from statistics and archives. An external collector should include it in each frame: without a camera from either source, operator labels stay hidden. |

For a given round, take the total damage from the last snapshot; do not sum cumulative values across frames. If the counter table disappears during settlement, the end frame reuses the last valid counters of the same round and flags where they came from. If the game later provides a settlement correction, the correction is recorded. Missing data, insufficient permissions, and structure mismatches never produce zero values.

The built-in Windows/Proton collector reads the local player's aggregated counters (client `2.8.01` aggregates `BattleStats` by `char_*` key before storing it in memory). External collectors may run as separate processes via `--collector <exe>` (or **Settings → Capture** in the GUI) and emit JSONL v5.

### Collector modes and selection order (Windows and Linux/Proton)

**Settings → Capture → Collector mode** defaults to **Read-only only** (`readonly`) on fresh installs and when upgrading an older `settings.json` that omits `collectorMode` with an empty `collectorPath` (older configs that already had a non-empty `collectorPath` migrate to `auto` while preserving that path). Standalone `arknights-damage-overlay.exe` follows the same rule: `readonly` by default, or `auto` if `--collector <exe>` is passed without `--collector-mode`.

- **Read-only only (`readonly`, default)**: always launches the bundled `arknights-damage-collector.exe`, ignoring any `collectorPath` or sibling enhanced binaries.
- **Auto (`auto`)**: tries collectors in order and automatically falls back to the next tier when an enhanced collector exits with code `10` (unsupported client) or `11` (hook denied/blocked):
  1. Explicit `collectorPath` (validated to exist before saving/restarting; on Linux/Proton, a non-`.exe` path runs natively via `--external-feed` with sibling `arknights-instance-collector.exe` as Tier 2 if present, then bundled `arknights-damage-collector.exe` as Tier 3).
  2. On Linux/Proton when `collectorPath` is empty: sibling `arknights-instance-collector` (native Linux ELF) → sibling `arknights-instance-collector.exe` (Wine/Proton) → bundled `arknights-damage-collector.exe`.
  3. On Windows when `collectorPath` is empty: sibling `arknights-instance-collector.exe` → bundled `arknights-damage-collector.exe`.
- **Enhanced only (`enhanced`)**: requires the explicit `collectorPath` or a sibling enhanced binary (`arknights-instance-collector` / `arknights-instance-collector.exe`) with no automatic fallback to read-only.

## JSONL v1/v2 (macOS metrics)

The macOS reader keeps its v1/v2 cumulative format. It does not report v3 poll sequences or player ownership. The live page, history and copied summaries show “Attribution unknown”. Recent DPS and HPS start a fresh window after a pause, a missed observation or a gap longer than three game seconds. Its optional board positions feed the live labels but are not persisted in macOS captures. Snapshots containing healing use `schema_version: 2`; legacy damage-only samples retain v1. Grouping, cumulative-counter and settlement rules are unchanged. Consumers must check the version; the existing v1-only replay viewer does not accept v2.

| Field | Meaning |
| --- | --- |
| `schema_version` | `2` when healing counters are supplied |
| `operators.<key>.healing` | Nonnegative cumulative client healing counter, separate from all damage totals; absent means unavailable, never zero |

Average HPS divides healing by `game_seconds`; recent HPS uses observed counter differences within the last five game seconds.

## Verification

`cargo test --locked` checks the format and behavior against offline memory samples.

## License

Copyright © the Arknights Damage Collector contributors. Licensed under the MIT License; see [LICENSE](LICENSE).

Third-party material and its licenses are listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) and, for the macOS app, [macos/THIRD-PARTY-NOTICES.txt](macos/THIRD-PARTY-NOTICES.txt). The operator name table is MAA's data under AGPL-3.0; packages ship it unmodified with its license. Packages also carry `THIRD-PARTY-LICENSES.txt`, generated at packaging time, with the licenses of the Rust crates and frontend packages built into the programs; it names the few whose package ships no license text. This project is not affiliated with or endorsed by Hypergryph; Arknights and its game data belong to their rights holders.
