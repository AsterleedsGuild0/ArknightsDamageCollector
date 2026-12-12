# Garrison Protocol Damage Collector

English | [简体中文](README.zh-CN.md)

The Apple Silicon [macOS real-time DPS/HPS app](macos/README.md) reuses an existing verified client, with the shared Tauri frontend and widget settings, automatic startup, and native damage, status and chart windows. Operator labels require verified local ownership, which the current Mac source cannot establish. It is not a fresh-user installer; final settlement capture and game performance remain limited.

A standalone Windows x64 Rust console program. It reads only the cumulative damage and healing of each operator in the Garrison Protocol (卫戍协议) mode from the official Arknights PC client, and during battles the tiles your deployed operators stand on. It does not capture network traffic or produce per-hit logs. The first supported target is the battle layout of PC client `2.8.01`. Other game versions, and readings that fail validation, are not supported.

**Read-only does not mean risk-free.** Reading the game process may violate the game's terms of service or trigger its protection mechanisms. The program does not modify or inject into the game, does not try to bypass protection, and never elevates the collector itself. The collector only prevents a second instance of itself; do not run other tools that read the same game process at the same time.

## Running

Requires Rust 1.90+ and the Windows x64 MSVC toolchain. Start it manually once; it waits for the game and for a battle to begin. It does not register a service, a scheduled task, or a startup entry. Press Ctrl+C to stop.

The collector exits with an error if it runs below medium integrity, because such a process cannot find a game started as administrator and would otherwise wait for it forever. Its program file may carry a Low integrity label, usually inherited from its folder (`icacls <folder>` lists `Mandatory Label\Low Mandatory Level`): move the programs to another folder, or set the label back with `icacls <folder> /setintegritylevel (OI)(CI)Medium`. Or whatever started it runs at low integrity, such as a sandbox: start it from a normal terminal or Explorer instead.

```powershell
cargo run --release --locked
cargo run --release --locked -- --output-dir ./captures
```

By default, the collector can ask for UAC consent only when its standard input, output, and error are all attached to a terminal. If any of those streams is not attached to a terminal, access denial produces an error and a nonzero exit status instead of a prompt. Redirecting one stream to another does not necessarily detach it from the terminal: for example, `2>&1` in `cmd.exe` can leave standard error attached. Use `--no-uac` to prevent a prompt even in a terminal, including for unattended jobs that inherit terminal handles. Use `--allow-uac` to allow a prompt even without a terminal. The two options cannot be combined.

The collector always tries with its current privileges first. It can ask Windows for consent only if it is not already elevated and opening a read-only handle to the verified official client fails at `open_read_handle` with `os error 5`. It asks at most once per run. If you cancel, the collector reports an error and exits without retrying. If you approve, only the read-only worker runs elevated; the main process still writes the JSONL.

Exiting the main process disconnects the child's data channel.

Records are saved to `%LOCALAPPDATA%\ArknightsDamageCollector\captures` by default. A file is created only after a valid frame with operator counters is received. Each record is flushed as soon as it is written, so readers can open a file that is still being written. If the last line is incomplete, wait for it or ignore it; never treat it as zero.

## GUI and overlay (experimental)

On Windows and Linux/Proton the Live page subscribes on launch. Select Start to run the overlay. The GUI passes `--live` to receive damage, healing, DPS/HPS and placement updates. Pause display freezes the view while the collector keeps recording. Resume catches up to the latest observation. Use Stop on the Overlay page to stop recording. On macOS the app connects automatically and Pause collection stops the reader.

A dual-axis chart can show DPS and HPS together. When only one axis has data the title follows its metric. A gap over five game seconds resets the recent-rate baseline. Retain the previous result for 1 to 3600 seconds or set 0 to keep it until the next battle.

When you start the overlay on its own, its collector runs in the background with no terminal input or output, even if you launched the overlay from a terminal. Pass `--allow-uac` to the overlay if you want the collector to be able to ask for consent.

`arknights-damage-gui` is a settings window and launcher. Its Overlay page starts `arknights-damage-overlay.exe` with the saved settings; the overlay starts the collector and shows the battle in widgets over the game window (below). The GUI always starts the collector with `--allow-uac`, so when Windows denies the read handle, for example because the game runs as administrator, the collector asks once for UAC consent to start its read-only worker. If the collector exits, for example because another collector is already running or the UAC prompt was cancelled, the overlay exits too and the GUI shows why; Start tries again. Stop, or closing the GUI, ends the overlay and the collector and returns once both are gone. If the GUI ends abnormally, Windows ends them with it; under Proton they stop when the game closes, and the next Start ends them first. Overlays and collectors started outside the GUI are never stopped. On Windows the widgets stay visible when the game loses focus, as long as the game window is on screen and not minimized. Normal windows in front of the game cover the corresponding parts of the widgets. Under Proton, outside edit mode, the widgets show only while the game is active. The widgets keep your last totals through preparation, events and spectating. Operator labels disappear when you stop fighting. Your next battle clears the totals; the Overlay tab lets you set an earlier timeout. The Settings page has three tabs: Overlay (the widgets, and how long a finished battle's damage stays), Capture (an absolute capture directory), and Operator names (below). Settings are saved as `settings.json` in the app config directory. Only one GUI runs at a time: starting it again brings the open window forward instead. Wayland compositors may refuse it the focus; the window then only asks for attention.

Each widget is a click-through window of its own. The damage meter lists each operator's damage, damage and healing per second over the last 5 seconds of game time, and share of the round's damage, with a bar for the share. The status line shows the collector's status. The chart draws damage per second, healing per second, or cumulative damage over the last 10 to 600 seconds, one line per operator or one for all of them. During battles, a label centered over each of your deployed operators shows one selected figure per line: Damage, DPS, HPS or Share in the first column, with the numbers lined up at the left of the second. The game table the collector reads is keyed by operator, so if you deploy two copies of the same operator, both labels show their combined figures. The Overlay tab turns each widget on and off, and sets its scale, opacity and background, the font, size, weight and color of each of its texts, and what it shows; Save applies the settings to a running overlay at once. To move the meter, status line or chart, turn on Edit mode on the Overlay page while the overlay runs: each enabled one shows with a border and its name, using a made-up battle if there is no real one. Drag a widget to move it, or turn the mouse wheel over it to scale it. On Windows the widget follows the pointer; under Wine on Linux it stays put while a click-through copy follows the pointer, then moves to the copy's position when you release the button. The GUI saves each move. Positions are fractions of the game window, so the widgets follow it when it is resized. Operator labels have no position of their own. They use the camera model of [Arknights-Tile-Pos](https://github.com/yuanyan3060/Arknights-Tile-Pos) (MIT) and two camera positions fitted to season 3 garrison protocol battle screenshots. Your operators' map rows determine the camera: rows 28–35 for your own board, or rows 13–20 for the arena shared with an opponent, fitted to its panorama view. No labels show if you have no operators on the board, they span both areas, or any stand in other rows. The overlay does not read the game's live camera, so labels are misplaced while an operator's details are open or another arena view is selected. Labels show only during battles on those maps, in a game window at least as wide as 16:9; a later season with another board or camera needs a new fit. Started on its own, the overlay reads the same configuration from `--config <file>`, a JSON file holding the `overlay` object of `settings.json`; on standard input it takes `config <json>` and `edit on` or `edit off`, and it reports each move on standard output as a `layout` line.

**Outside docking (Windows, macOS and Linux/Proton).** In Settings → Overlay, expand the meter, status line or chart. Docking defaults to **Inside game window**. Choose the left, right or automatic side, then save. In edit mode you can also drag the pointer past either side to dock, drag vertically to adjust the height or drag back inside to undock. The widgets stack without overlapping on each side. Auto prefers the wider margin on the game's display. When space runs out, widgets try the other side. If neither margin fits the full layout, the meter stacks its values and the chart moves its legend below the plot. Widgets that still do not fit temporarily return to their saved inside positions. Selecting **Inside game window** restores that position. Operator labels stay on the board.

On the Overlay page, **Restore default positions** undocks the meter, status line and chart and returns them to their original positions inside the game window. Scale, styling and visibility settings stay unchanged.

In Settings → Overlay, **Restore defaults** resets all settings on that tab, including retention, visibility, positions, scales, styles and displayed fields. Choose **Undo** in the notification to revert the reset. Both actions save automatically and apply to a running overlay immediately. Language, capture directory and operator name settings stay unchanged.

When the overlay exits with an error, the Overlay page offers **Copy troubleshooting info**, even if there is no error message. The report includes the program version, the expected collector path, the program the GUI started and its arguments, the exit code, and the error as shown. It asks a local AI agent to investigate read-only without elevating privileges, changing integrity labels, or disabling a sandbox. If the cause remains unclear or the evidence points elsewhere, it asks for an issue draft with personal paths removed and no capture files attached. The report contains full paths and launch arguments; with clipboard sync enabled, the text can sync to other devices.

The GUI and the overlay are in English or Simplified Chinese. By default they follow the system language: Simplified Chinese if it comes first among the system's preferred languages that have a translation, English otherwise. On Windows these are the display languages; on Linux, the `LANGUAGE` list followed by the locale from `LC_ALL`, `LC_MESSAGES` or `LANG`. The language button in the title bar switches at once between English, Simplified Chinese, and the system language, and the choice is saved in `settings.json`. The GUI starts the overlay with `--lang` set to the language it shows and sends a running overlay every later change on its standard input (`lang zh-CN`), so both always match; an overlay started on its own follows the Windows display language. The widgets show operator names and the collector's status in the same language; collector errors other than "another collector is already running", running below medium integrity, and a cancelled UAC prompt appear as the collector writes them.

Operator names come from MAA's `battle_data.json` ([MaaAssistantArknights/MaaResource](https://github.com/MaaAssistantArknights/MaaResource), AGPL-3.0), which MAA updates with each CN game update. It names every CN operator in Simplified Chinese and, once the operator is on the global server, in English; until then the English widgets show the Chinese name. Operators that share a name across classes, such as Amiya's forms, show their class: 阿米娅（近卫）, Amiya (Guard). When the GUI starts, it downloads the file: from GitHub, else through jsDelivr, else from the custom HTTPS URL, if one is set. The Operator names tab shows the table in use, updates it on demand, turns the update at startup off, and sets the custom URL. A download replaces the GUI's copy, `operators.json` in the app data directory, only if it is such a table; a running overlay shows new names after its next start. The GUI passes the first usable table to the overlay with `--operators`: its own copy, else `operators.json` next to the programs. A damaged table, such as a truncated file, is passed over, and the GUI shows a warning; without a usable table, operators show their codenames, such as `ghost`. The names never stop the overlay: started on its own, it tries `--operators`, then `operators.json` next to it, then codenames.

Keep `arknights-damage-gui`, `arknights-damage-overlay.exe`, `arknights-damage-collector.exe`, and `operators.json` (a copy of MAA's `battle_data.json`) from the same checkout in one folder. Building needs Rust 1.90+ and [Bun](https://bun.sh); on Linux also the Tauri WebKitGTK prerequisites. On Windows the GUI needs the Microsoft Edge WebView2 Runtime, which Windows 11 includes; on Windows 10 install the Evergreen Runtime from Microsoft if it is missing. On Windows, these commands put all four in `target\release`:

```powershell
cargo build --locked --release -p arknights-damage-collector -p arknights-damage-overlay
curl.exe -fsSLo target\release\operators.json https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main/resource/battle_data.json
cd gui
bun install --frozen-lockfile
bun run tauri build --no-bundle -- --locked
```

On Linux with Proton, run the Linux build of the GUI next to the Windows builds of the overlay and collector. Start the game first: the GUI starts the overlay inside the game's Wine/Proton session, so the overlay and collector see the game. There the widgets appear once the pointer is over the game, and an absolute Linux capture directory is passed to the collector as a `Z:` path.

`scripts/dist-linux.sh` builds that folder on Linux x86-64: into `dist/`, or into the folder it is given, such as `scripts/dist-linux.sh ~/adc-dist`. It builds the Linux GUI and cross-compiles the overlay and collector for Windows with llvm-mingw, which it downloads once (a pinned, checksummed release) unless `LLVM_MINGW` points to one. It adds `libunwind.dll`, which those two programs load, and a fresh `operators.json`. It needs rustup, Bun, curl and the Tauri WebKitGTK prerequisites. The folder only changes once everything is built, file by file, so a GUI started from it keeps running and other files there stay.

## JSONL v3 (Windows and Linux/Proton)

Each line is a cumulative snapshot, not a damage event. Group by `capture_id`, `stream_id` and `round_marker`. A new client attachment gets a new stream ID. The marker is not the HUD round: ordinary combat and joint defense in one HUD round are separate, as are restarts, backward clocks and resets of the live counter table.

The collector waits through preparation and battle preload. It starts a group only in active combat with your view and an exclusively assigned battle side. Spectating, a pause or an ambiguous side suspends recording and hides operator labels. When you switch back, recording resumes even if the overlay's retention timer has expired.

**Estimated** means that the current view is yours but the cumulative table may include another player's counts. The game groups by operator, not by player. Joining or reconnecting to a nonempty table, switching back or missing samples can cause this. A verified empty table in your battle establishes a clean baseline; a missing table does not. Even continuous polling cannot detect every switch between samples. For confirmed totals only, use the last `estimated: false` snapshot in a group, if any; it may be partial.

In ordinary combat the local completion flag can end your battle before other players finish. Joint defense and Boss battles use the shared battle state's completion or end transition, not the previous ordinary battle's flag. A hidden Boss uses the same rules if the client reports a Boss battle. A result can be partial and need not have `ended: true`. Use the collector and overlay from the same release.

| Field | Meaning |
| --- | --- |
| `schema_version` | `3`; v2 lacked `sequence` and `estimated`, v1 also lacked `healing` and `board` |
| `source_layout` | Layout identifier used by the collector; not a portable process address |
| `capture_id`, `stream_id` | ID of this capture session and of this client connection |
| `sequence` | Increasing observation number within the stream, shared with overlay status events. A view switch detected after reading counters gets its own number. Do not calculate rates across gaps. |
| `estimated` | `true` if ownership of the cumulative counters is uncertain; applies to damage, healing and derived rates |
| `round_marker`, `frame`, `game_seconds`, `ended` | Round grouping, game frame number, in-game time, end flag |
| `counters_carried_forward` | `true` when settlement reuses the last valid counters from the same round. Keep these totals, but do not use them to calculate DPS or HPS, even as a baseline for a later correction. |
| `operators` | Five cumulative counters, keyed by the operator's raw key: the damage `physical`, `arts`, `true_damage` and `elemental`, and `healing` |
| `board` | During battles: `level` (the game's level path), `width` and `height` of the map in tiles, and `units`, one entry per deployed operator of this player with its `key`, `col` (from the left), `row` (from the top) and tile `height` type (0 ground, 1 high ground). Absent at settlement or when deployment could not be verified consistently |

For a given round, take the total damage from the last snapshot; do not sum cumulative values across frames. If the counter table disappears during settlement, the end frame reuses the last valid counters of the same round and flags where they came from. If the game later provides a settlement correction, the correction is recorded. Missing data, insufficient permissions, and structure mismatches never produce zero values.

The first version does not record the leaderboard or teammate damage. A future collector for Arch Linux may write the same format with its own implementation; it does not have to share the Windows reading code.

## JSONL v1/v2 (macOS metrics)

The macOS reader keeps its v1/v2 cumulative format. It does not report v3 poll sequences or player ownership. The live page, history and copied summaries show “Attribution unknown”. Recent DPS and HPS start a fresh window after a pause, a missed observation or a gap longer than three game seconds. Its optional board positions feed the live labels but are not persisted in macOS captures. Snapshots containing healing use `schema_version: 2`; legacy damage-only samples retain v1. Grouping, cumulative-counter and settlement rules are unchanged. Consumers must check the version; the existing v1-only replay viewer does not accept v2.

| Field | Meaning |
| --- | --- |
| `schema_version` | `2` when healing counters are supplied |
| `operators.<key>.healing` | Nonnegative cumulative client healing counter, separate from all damage totals; absent means unavailable, never zero |

Average HPS divides healing by `game_seconds`; recent HPS uses observed counter differences within the last five game seconds. The counter's treatment of overhealing is not yet verified.

## Verification

`cargo test --locked` checks the format and behavior against offline memory samples. It does not connect to the game and is no substitute for end-to-end acceptance in a real match.
