# Garrison Protocol Damage Collector

English | [简体中文](README.zh-CN.md)

A standalone Windows x64 Rust console program. It reads only the all-target cumulative damage of the Garrison Protocol (卫戍协议) mode from the official Arknights PC client. It does not capture network traffic or produce per-hit logs. The first supported target is the battle layout of PC client `2.8.01`. Other game versions, and readings that fail validation, are not supported.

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

When you start the overlay on its own, its collector runs in the background with no terminal input or output, even if you launched the overlay from a terminal. Pass `--allow-uac` to the overlay if you want the collector to be able to ask for consent.

`arknights-damage-gui` is a settings window and launcher. Its Overlay page starts `arknights-damage-overlay.exe` with the saved settings; the overlay starts the collector and shows per-operator total damage and 5-second DPS in a click-through panel over the game window. The GUI always starts the collector with `--allow-uac`, so when Windows denies the read handle, for example because the game runs as administrator, the collector asks once for UAC consent to start its read-only worker. If the collector exits, for example because another collector is already running or the UAC prompt was cancelled, the overlay exits too and the GUI shows why; Start tries again. Stop, or closing the GUI, ends the overlay and the collector and returns once both are gone. If the GUI ends abnormally, Windows ends them with it; under Proton they stop when the game closes, and the next Start ends them first. Overlays and collectors started outside the GUI are never stopped. On Windows the panel shows while the game window is on screen and not minimized, also while another window is active; windows in front of the game cover the panel too. Under Proton it shows only while the game window is active. When a battle ends, the panel keeps its damage through preparation and events until the next battle starts, which clears it; to clear it sooner, set how long it stays after the battle on the Overlay tab (the overlay's `--keep <seconds>`). The Settings page has three tabs: Overlay (panel scale, position, and how long a finished battle's damage stays), Capture (an absolute capture directory), and Operator names (below). Settings are saved as `settings.json` in the app config directory. Only one GUI runs at a time: starting it again brings the open window forward instead. Wayland compositors may refuse it the focus; the window then only asks for attention.

When the overlay exits with an error, the Overlay page offers **Copy troubleshooting info**, even if there is no error message. The report includes the program version, the expected collector path, the program the GUI started and its arguments, the exit code, and the error as shown. It asks a local AI agent to investigate read-only without elevating privileges, changing integrity labels, or disabling a sandbox. If the cause remains unclear or the evidence points elsewhere, it asks for an issue draft with personal paths removed and no capture files attached. The report contains full paths and launch arguments; with clipboard sync enabled, the text can sync to other devices.

The GUI and the overlay are in English or Simplified Chinese. By default they follow the system language: Simplified Chinese if it comes first among the system's preferred languages that have a translation, English otherwise. On Windows these are the display languages; on Linux, the `LANGUAGE` list followed by the locale from `LC_ALL`, `LC_MESSAGES` or `LANG`. The language button in the title bar switches at once between English, Simplified Chinese, and the system language, and the choice is saved in `settings.json`. The GUI starts the overlay with `--lang` set to the language it shows and sends a running overlay every later change on its standard input (`lang zh-CN`), so both always match; an overlay started on its own follows the Windows display language. The panel shows operator names and the collector's status in the same language; collector errors other than "another collector is already running", running below medium integrity, and a cancelled UAC prompt appear as the collector writes them.

Operator names come from MAA's `battle_data.json` ([MaaAssistantArknights/MaaResource](https://github.com/MaaAssistantArknights/MaaResource), AGPL-3.0), which MAA updates with each CN game update. It names every CN operator in Simplified Chinese and, once the operator is on the global server, in English; until then the English panel shows the Chinese name. Operators that share a name across classes, such as Amiya's forms, show their class: 阿米娅（近卫）, Amiya (Guard). When the GUI starts, it downloads the file: from GitHub, else through jsDelivr, else from the custom HTTPS URL, if one is set. The Operator names tab shows the table in use, updates it on demand, turns the update at startup off, and sets the custom URL. A download replaces the GUI's copy, `operators.json` in the app data directory, only if it is such a table; a running overlay shows new names after its next start. The GUI passes the first usable table to the overlay with `--operators`: its own copy, else `operators.json` next to the programs. A damaged table, such as a truncated file, is passed over, and the GUI shows a warning; without a usable table, operators show their codenames, such as `ghost`. The names never stop the overlay: started on its own, it tries `--operators`, then `operators.json` next to it, then codenames.

Keep `arknights-damage-gui`, `arknights-damage-overlay.exe`, `arknights-damage-collector.exe`, and `operators.json` (a copy of MAA's `battle_data.json`) from the same checkout in one folder. Building needs Rust 1.90+ and [Bun](https://bun.sh); on Linux also the Tauri WebKitGTK prerequisites. On Windows the GUI needs the Microsoft Edge WebView2 Runtime, which Windows 11 includes; on Windows 10 install the Evergreen Runtime from Microsoft if it is missing. On Windows, these commands put all four in `target\release`:

```powershell
cargo build --locked --release -p arknights-damage-collector -p arknights-damage-overlay
curl.exe -fsSLo target\release\operators.json https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main/resource/battle_data.json
cd gui
bun install --frozen-lockfile
bun run tauri build --no-bundle -- --locked
```

On Linux with Proton, run the Linux build of the GUI next to the Windows builds of the overlay and collector. Start the game first: the GUI starts the overlay inside the game's Wine/Proton session, so the overlay and collector see the game. There the panel appears once the pointer is over the game, and an absolute Linux capture directory is passed to the collector as a `Z:` path.

`scripts/dist-linux.sh` builds that folder on Linux x86-64: into `dist/`, or into the folder it is given, such as `scripts/dist-linux.sh ~/adc-dist`. It builds the Linux GUI and cross-compiles the overlay and collector for Windows with llvm-mingw, which it downloads once (a pinned, checksummed release) unless `LLVM_MINGW` points to one. It adds `libunwind.dll`, which those two programs load, and a fresh `operators.json`. It needs rustup, Bun, curl and the Tauri WebKitGTK prerequisites. The folder only changes once everything is built, file by file, so a GUI started from it keeps running and other files there stay.

## JSONL v1

Each line is a cumulative snapshot, not a damage event. A round is identified by `capture_id`, `stream_id`, and `round_marker`. A reconnect gets a new stream ID. `round_marker` is a grouping marker internal to the collector, not the round number shown in the game HUD.

| Field | Meaning |
| --- | --- |
| `schema_version` | File format version, currently `1` |
| `source_layout` | Layout identifier used by the collector; not a portable process address |
| `capture_id`, `stream_id` | ID of this capture session and of this client connection |
| `round_marker`, `frame`, `game_seconds`, `ended` | Round grouping, game frame number, in-game time, end flag |
| `counters_carried_forward` | Whether the end frame reuses earlier valid counters from the same round because the counter table has disappeared |
| `operators` | Four kinds of cumulative damage, keyed by the operator's raw key: `physical`, `arts`, `true_damage`, `elemental`; healing is not included |

For a given round, take the total damage from the last snapshot; do not sum cumulative values across frames. If the counter table disappears during settlement, the end frame reuses the last valid counters of the same round and flags where they came from. If the game later provides a settlement correction, the correction is recorded. Missing data, insufficient permissions, and structure mismatches never produce zero values.

The first version does not record the leaderboard or teammate damage. A future collector for Arch Linux may write the same format with its own implementation; it does not have to share the Windows reading code.

## Verification

`cargo test --locked` checks the format and behavior against offline memory samples. It does not connect to the game and is no substitute for end-to-end acceptance in a real match.
