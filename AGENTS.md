# Repository Guidelines

## Project Overview

`arknights-damage-collector` is a Windows x64 Rust CLI. It reads cumulative per-operator damage and healing in the garrison protocol mode (卫戍协议, `AutoChessGameMode`) from the official Arknights PC client through read-only process memory. During battles it also reads the tiles this player's deployed operators stand on. It streams validated snapshots over a local pipe and optionally archives JSONL in batches. Only client data layout `2.8.01` is supported (`record::LAYOUT = "windows-pc-2.8.01"`). Out of scope for the collector: per-hit events, overlays, packet capture, memory writes or injection, protection bypass, leaderboard and teammate damage.

The repo is a Cargo workspace: the collector at the root, the Win32 overlay `overlay/win32`, and the Tauri GUI `gui/src-tauri`. The GUI starts the overlay with its saved settings, and the overlay starts the collector and reads its JSONL from stdout, not a file; neither reads the game's memory. The overlay only queries the game's window and image name; on Linux the GUI reads the game's `/proc/<pid>/comm` and `/proc/<pid>/environ` to join its Wine session. The only network access is the GUI's HTTPS download of the operator name table, MAA's `battle_data.json`.

## Architecture & Data Flow

The collector is a single binary crate. Its modules are declared in `src/main.rs`, and shared items are `pub(crate)`.

1. `collect()` first exits with `check_integrity` if the process runs below medium integrity (`uac::below_medium_integrity`), where a game started as administrator never shows up. Without a client it checks every 500 ms. Once attached, the readers check the target before sampling. `windows::discover()` returns `Target::{Idle, MultipleGames, Game(pid)}` by exact `Arknights.exe` basename. It never chooses between multiple clients.
2. `Monitor::step()` manages attachments. `Reporter` prints changed notices and `Stream::dispatch` sends each lifecycle transition in order, including every change within one elevated batch. For a new PID, `Game::attach()`:
   1. Opens a limited query handle.
   2. Checks the image basename, that the image is on a local drive (a drive-letter path whose drive is not `DRIVE_REMOTE`, checked before the file is opened), the x64 PE32+ headers, and the Authenticode publisher `Shanghai Hypergryph Network Technology Co., Ltd.`. A process that fails one of these, has no valid signature, or denies the query handle with Win32 `5` is `Unsupported`, never fatal: any program can take the game's name.
   3. Opens a `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ` handle and uses `CompareObjectHandles` to guard against PID reuse.
   4. Locates the sibling `GameAssembly.dll` image.

   Each new attachment gets `stream_id += 1` and a fresh `RoundHistory`.
3. `sampling::Sampler` calls `Decoder::sample_stats()` for overlay sessions or `Decoder::sample()` for standalone capture. `worker::classify()` maps `Snapshot::{Waiting, State(Phase), Live(Frame)}` to one `worker::Message` each. For `Snapshot::Interrupted(frame)` it emits `Message::Frame(frame)` followed by `Message::State(Phase::Uncertain)` to break the rate window. Preload and begin report `Starting` without a marker. Only a confirmed local `MAIN` opens a group, even before counters arrive. The ordinary seat's completion flag, the current battle state's completion or `END` can settle an existing group. Joint defense and Boss battles do not use the ordinary seat's flag. Phases are not written to JSONL.
4. `Message::Frame` goes through `RoundHistory::observe()`, which deduplicates frames and carries counters forward at settlement, then to `Recorder::publish()`.
5. Elevated path: `uac::Session::launch()` starts the same executable with `ShellExecuteExW("runas")` and the hidden arguments `--uac-reader <token> <parent_pid> <game_pid>`. The child runs `worker::serve()` and streams `Message`s over a named pipe. The parent drains up to 8 messages per tick. **Only the parent writes files.**

Error outcomes are decided by `io::ErrorKind` and raw Win32 codes:

|Condition|Outcome|
|---|---|
|`Unsupported` from attach or sampling|`Monitor::reject()`: the PID stays `Notice::Locked` until the client is gone or a different PID appears|
|`InvalidData`, `UnexpectedEof`, Win32 `299`/`487`/`998` while sampling|`Message::InvalidFrame`, then `Phase::Rechecking`; nothing is written|
|`Snapshot::Waiting` or attach `Ok(None)`|`Phase::Loading`; retry on the next tick|
|Stage `open_read_handle` with raw Win32 `5`|The only UAC trigger: the process must not already be elevated, and the UAC policy must allow it; otherwise fatal|
|Anything else, including UAC cancel `1223`|Fatal: `run()` returns the error and the process exits with code 1|

JSONL v4 rules (`src/record.rs`, `README.md`):

- Each line is a cumulative snapshot (`schema_version: 4`), not a delta. Group lines by `(capture_id, stream_id, round_marker)`; take damage and `healing` for each operator from the last line. Never sum frames or add healing to damage.
- Optional `board.camera` holds a verified `CameraPose` for standalone capture. The overlay uses `camera_link` instead. Never turn camera motion into a statistics message, sequence gap or archive entry.
- The optional frame-level `board` holds `level` (the level path), `width`, `height` (map size in tiles) and `units`. Each unit has `key`, `col` from the left, `row` from the top, and tile `height` type (0 ground, 1 high ground). Omit `board` at settlement or when it cannot be read consistently.
- `sequence` orders observations within a stream, including status-only polls. Exact consecutive duplicate live frames count once. `round_marker` groups local engagements by data center, seat, HUD round and kind. A new identity, restart, backward clock or live counter reset opens a new group. Settlement corrections do not.
- `estimated` flags a nonempty table without a continuous local history from an observed empty table. Missing pointers are not a clean baseline. Keep the original quality on carry-forward.
- `counters_carried_forward: true` marks an ended frame whose counter table had disappeared. Its counters are copied from the last frame of the same round. A later non-empty settlement can correct it.
- Never fill missing data with zeros. The format is platform-independent; a field change is a schema change, so bump `schema_version` and update the field table in both `README.md` and `README.zh-CN.md`.

## Key Directories

- `src/`: all collector code. Unit tests live in `#[cfg(test)] mod tests` at the end of each file.
- `gui/`: Tauri 2 configuration GUI (Bun, Vue 3, TypeScript, Vuetify `md3` blueprint, Pinia, vue-i18n). `gui/src-tauri` is the crate `arknights-damage-gui`: settings JSON in the app config directory, the operator name table in the app data directory, and the overlay launcher (directly on Windows; on Linux inside the running game's Wine/Proton session), which always passes `--allow-uac`. The frontend lives in `gui/src`; its text is in `gui/src/locales/`.
- `overlay/`: experimental overlays outside the collector build. `win32/` (crate `arknights-damage-overlay`) starts the collector in a kill-on-close job, follows its JSONL and exits with its exit summary. Each widget has its own click-through layered window over the game. Finished battle figures stay until the next local battle starts or `keepSeconds` expires (`0`: no timeout). Other tools: `quickshell/shell.qml` (niri layer-shell overlay for JSONL captures), `win32-probe/` (standalone layered-window probe outside the workspace), and `proton-run.sh` (runs a Windows executable in the game's Proton session). Usage is in each file's header.
- `scripts/dist-linux.sh [dir]`: builds the Linux distribution (Linux GUI, Windows overlay and collector cross-built with a pinned, checksummed llvm-mingw it caches in `~/.cache/adc-toolchain`, `libunwind.dll`, a fresh `operators.json` with MAA's license, `LICENSE`, `THIRD-PARTY-NOTICES.txt`, the generated `THIRD-PARTY-LICENSES.txt` and llvm-mingw's license) into `dist/` or `dir`, replacing files by rename only after every step succeeded.
- Generated output (`target/`, `dist/`, `captures/`, `*.jsonl`) is gitignored. The repo has no `tests/`, `docs/`, CI, toolchain pin, or rustfmt/clippy config.

## Development Commands

Run these from the repo root on Windows x64 in PowerShell 7:

```powershell
cargo build --locked
cargo fmt --check
cargo clippy --locked --all-targets
cargo test --locked
cargo test --locked battle::tests            # one module: main|battle|record|uac|windows|worker
cargo run --locked -- --help                 # offline smoke check, does not touch the game
cargo run --release --locked -- --output-dir ./captures   # live capture: needs explicit authorization; Ctrl+C stops
cargo run --release --locked -- --allow-uac  # explicitly permits UAC without a terminal; same live authorization
```

`src/main.rs` starts with `compile_error!` for every target except Windows x86-64, so even `cargo check` fails on Linux or macOS hosts; workspace commands there must name packages with `-p`.

Workspace members on any host (Linux needs the Tauri WebKitGTK prerequisites):

```bash
cargo test --locked -p arknights-damage-overlay -p arknights-damage-gui
cargo clippy --locked -p arknights-damage-overlay -p arknights-damage-gui --all-targets -- -D warnings
cd gui && bun install --frozen-lockfile && bun run typecheck && bun run lint && bun run build
cd gui && bun run tauri dev                  # GUI with the Vite dev server
cd gui && bun run tauri build --no-bundle    # release GUI for this host
curl -fsSLo target/release/operators.json https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main/resource/battle_data.json   # name table shipped next to the programs
scripts/dist-linux.sh ~/adc-dist             # Linux GUI + Windows overlay and collector in one folder (default dist/)
```

From Linux, `cargo build --locked --release --target x86_64-pc-windows-gnullvm -p arknights-damage-collector -p arknights-damage-overlay -p arknights-damage-gui --features tauri/custom-protocol` cross-builds all three with an llvm-mingw toolchain (set `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` to its `x86_64-w64-mingw32-clang` and put its `bin` on `PATH`; build `gui/dist` first; without `tauri/custom-protocol` the GUI would be a dev build that loads `http://localhost:5173` instead of embedding `gui/dist`, so `gui/src-tauri/build.rs` fails such a release build); `scripts/dist-linux.sh` does this for the overlay and collector. These builds load `libunwind.dll`, and the GUI also `WebView2Loader.dll`, from next to the executable; release builds use the MSVC toolchain.

## Code Conventions & Common Patterns

- Use rustfmt defaults: `snake_case` for functions and fields, `PascalCase` for types. Small private helpers have short names (`require`, `invalid`, `unsupported`, `owned`, `wide`, `stage`). Do not add `anyhow` or `thiserror`.
- **Errors**: use `io::Result` everywhere. Behavior depends on `ErrorKind` and `raw_os_error()`, so never stringify an error before it is classified (`AttachFailure::should_request_uac`, `worker::classify`). Add context with `stage("snake_case_stage", err)`, for example `discover_process`, `open_read_handle`, `sample_frame`, `write_capture`, or `uac_channel`. Worker failures cross IPC as `Message::Failure { stage, os_error, detail }`.
- **Decoder validation** (`src/battle.rs`):
  - `require(cond, "static reason")` produces `InvalidData`.
  - Check every pointer with `pointer()` (range and 8-byte alignment) and every managed object by IL2CPP class name and namespace.
  - Use bounded fixed buffers (`MAX_ROWS = 128`, `MAX_KEY = 110`).
  - `BattleController.playerSide` selects a map side, not a phase or seat. Before reading counters, verify the garrison state, `selfPlayerIndex`, observer indices and exclusive seat-to-side mapping. Ordinary combat also checks the local seat's `SelfBattleRoundStatus`. Never read counters while spectating or when the current side is ambiguous. Resume in the local view, marking potentially mixed counters as estimates.
  - Recheck operator rows, list headers, counter source and garrison ownership. Use `same_tick` to verify battle identity, state, side and clock. Any mismatch rejects the frame. After attempting the optional board read, recheck the source, view and battle even if the board is unavailable. A forward tick alone drops only the board. A recheck error, such as a change of ownership, returns `Snapshot::Interrupted` with the validated counters and no board.
  - `Reader::board` intersects `runtimeCard2Chess` with the live `UnitManager.<characters>` slots (only the first `<count>` entries of `m_items`). Require the local `ChessInst.playerIndex`, matching sides, matching card key and `cardUid` on both objects, and a `Character` with a `char_` ID.
  - Follow `m_rootTile` → `Tile._data` → `TileData.heightType`. Find the data's index in `MapData.tiles`, then its unique cell in `MapData.map` (row-major `Int16[,]`). Skip a unit with no unique cell; never guess a position. Board read/validation failures, including changes detected when rechecking the live slots, count and references, yield `board: None`, not a failed damage frame.
  - Malformed data is never `Waiting` and never zero.
- **Layout constants**:
  - `ROOT_RVA` and the offsets and bounds at the top of `src/battle.rs` belong to client `2.8.01`, including the board layout (`MAP_DATA`, `UNIT_MANAGER`, `LEVEL_ID`, `CHARACTERS`, `UNIT_ITEMS`, `UNIT_COUNT`, `UNIT_SIDE`, `UNIT_ID`, `ROOT_TILE`, `TILE_DATA`, `HEIGHT_TYPE`, `MAP_GRID`, `MAP_TILES`, `ARRAY_BOUNDS`, `MAX_UNITS`, `MAX_MAP_SIDE`, `MAX_LEVEL`). Change layouts together with `record::LAYOUT` and the supported version in both READMEs.
  - `CharAdvancedStats` slots: physical `1`, arts `2`, true `3`, healing `4` (`healing`), elemental `5`; ignore slot `0`.
  - Only `char_` keys are kept.
- **`unsafe`**: allowed only at Win32 call sites. `src/windows.rs` annotates each block with `// SAFETY:`; `src/uac.rs` and most of `single_instance()` in `src/main.rs` do not. Wrap new handles in `OwnedHandle` immediately (`uac::owned`). Other resources use RAII guards (`TrustState`, `ComApartment`, `SecurityDescriptor`).
- **Collector concurrency**: use native statistics and camera threads sharing one verified read-only `Game` in the process that attached, including the elevated path. Statistics (`sampleHz`, default 50) use a bounded ordered queue of eight messages. Only the statistics reader owns `Decoder`; only the parent sequences and records observations. Camera checks (`cameraHz`, default 60) and overlay redraws (`refreshHz`, default 25) have separate deadlines. All three rates are 1–100 Hz. Skip missed ticks. Invalidate on view loss, discard in-flight reads on target changes, and drain queued statistics on Stop.
- **Injection seams**: `battle::Memory`, the `send` closure of `worker::serve`, and the `is_elevated` closure of `Consent::may_launch`.
- **State**: keep state in explicit enums and small structs (`Status`, `Source::{Local, Elevated}`, `Attached`, `Consent(bool)`, `Decoder { tracking, round }`, `RoundHistory { last }`). Extend these instead of adding loose flags.
- **Language**: docs come in pairs. `README.md` and `AGENTS.md` are English; `README.zh-CN.md` and `AGENTS.zh-CN.md` are Simplified Chinese. When you change one, update its counterpart in the same change. Code, comments, CLI help, and console text are in English. Keep commands, paths, and identifiers in their original form.
- **Interface text**: the GUI and the overlay show English and Simplified Chinese; add every new string to both. GUI text lives in `gui/src/locales/` (`en.ts` is the fallback, and `zh-CN.ts` is type-checked against it). GUI commands reject with an `Error` kind from `gui/src-tauri/src/error.rs`, which the frontend translates; only the system's own description (`detail`) is shown as is. Overlay text, including widget names, lives in `overlay/win32/src/text.rs`; its CLI usage and option errors stay English.
  - The GUI detects the system language with `detectLocale` from the backend's `system_languages` (`locale.rs`: the Windows display languages, or on Linux `LANGUAGE`, then `LC_ALL`, `LC_MESSAGES` or `LANG`), not from `navigator.languages`, which WebKitGTK cuts to one entry. It starts the overlay with `--lang` set to the language it shows. Its stdin commands are `lang <code>` for later language changes, `update <json>` for widget settings and their layout revision, and `edit on` or `edit off` for edit mode. Only an overlay started without `--lang` detects the Windows display language itself (`Lang::detect`, the same rule: Simplified Chinese for Chinese tags other than Hant or TW/HK/MO, otherwise English).
  - The standalone collector prints English. Its overlay sets `ARKNIGHTS_DAMAGE_OVERLAY_EVENTS=1` on the child for typed `adc-state ` events on stderr. `src/protocol.rs` defines the shared phase, event and schema. Match events and snapshots by stream and sequence in either order. `text.rs` translates phases by type, notices and fixed errors by their English text. Operator names come from MAA's `battle_data.json` via `--operators` or the bundled `operators.json`, else the codename.

Hard invariants:

- **Read-only**: request no process access beyond `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ`. No `WriteProcessMemory`, injection, or protection bypass.
- **Identity checks**: run the publisher, PE, and handle-identity checks before opening the read handle. Never pick one of several `Arknights.exe` processes.
- **UAC**:
  - Allow by default only when stdin, stdout, and stderr are all terminals. `--allow-uac` and `--no-uac` override the default and conflict with each other. The background overlay forwards `--allow-uac` only when passed; the GUI passes it on every Start.
  - At most once per run, because `Consent` is consumed before launch.
  - Triggered only as described in the table above.
  - No silent elevation and no retry after cancel.
- **IPC**:
  - The elevated worker never writes files.
  - Keep two-way authentication: the pipe client PID must equal the launched child, and the pipe server PID must equal the parent with the same native image path.
  - Also keep the 32-hex random token, the protected DACL, `PIPE_REJECT_REMOTE_CLIENTS`, the 10 s handshake, and `u32` little-endian length framing with a payload of 1 B to 64 KiB.
- **Recording**: `recordCaptures` defaults off for the overlay. The standalone CLI archives by default. The statistics worker sends `Message::Recording` before its first sample and at setting changes, in the same FIFO as observations. Apply the marker without consuming a sequence number. The parent buffers whole JSONL records (32 MiB maximum) and creates `<epoch_nanos>-<pid>.jsonl` with `create_new` only on the first nonempty flush. Flush at settlement, group change, mode or game exit, normal stop, recording off or the buffer limit. The elevated reader never writes files.
- **Single instance**: enforced by the `Local\ArknightsDamageCollector` named mutex.

## Important Files

|Path|Role|
|---|---|
|`src/main.rs`|Platform gate, argument parsing, `run`/`collect` loop, `Monitor`, `Consent`, single-instance mutex|
|`src/windows.rs`|Process discovery, client identity (PE, Authenticode), `Game` attach, `Memory` impl via `ReadProcessMemory`|
|`src/battle.rs`|Layout constants, `Memory` trait, `Decoder`, structural and stability validation|
|`src/battle/garrison.rs`|Windows PC 2.8.01 garrison state machine, local participation, settlement and card ownership|
|`src/worker.rs`, `src/sampling.rs`|`Message`, classification, elevated `serve` loop, independent readers, timekeeping and bounded delivery|
|`src/camera_link.rs`|Latest camera in a private session-local mapping. Pass its random token to the elevated reader only after pipe authentication. Match stream, round and formation before projection; never use this key as proof of ownership.|
|`src/uac.rs`|Elevation check, `runas` launch, named pipe and ready event, handshake, packet framing|
|`src/record.rs`|`Frame`/`OperatorDamage`, optional `Board` with `UnitTile` entries and `CameraPose`, `RoundHistory`, `Recorder`, JSONL v4 `Entry`|
|`README.md`, `README.zh-CN.md`|User docs (English, Simplified Chinese): usage, UAC behavior, widgets and JSONL v4 field table; keep in sync|
|`LICENSE`, `THIRD-PARTY-NOTICES.txt`|The project is GPL-3.0-or-later (`license` in each `Cargo.toml` and `gui/package.json`). The notices list ported or bundled third-party material (the camera model, MAA's name table; `macos/THIRD-PARTY-NOTICES.txt` for the macOS app). Both distribution scripts run `scripts/third-party-licenses.js <output> <target>=<packages>...` to write `THIRD-PARTY-LICENSES.txt`: the licenses of the crates each program links for its target (normal dependencies from `cargo metadata --filter-platform`, without procedural macros and build scripts) and of the frontend's `dependencies` with everything they depend on; it fails for a dependency with neither a license name nor a license file, and lists those whose package ships no license file (a few crates, such as `webview2-com`) with their license name, repository and published revision, stating that their texts are not reproduced. License files are collected from anywhere in a package, since one may cover only part of it; `gui/tests/licenses.test.js` (run by `bun test tests`; it runs Cargo offline for this host's target, so it needs the crates a host build of the GUI has downloaded, or `cargo fetch --locked`) checks one below a crate's root. `dist-linux.sh` adds llvm-mingw's license as `LLVM-MINGW-LICENSE.txt`. Both distribution scripts copy the two files into packages, next to `MAA-OPERATORS-LICENSE.txt`; add an entry when porting or bundling anything new|
|`AGENTS.md`, `AGENTS.zh-CN.md`|These guidelines (English, Simplified Chinese); keep in sync|
|`Cargo.toml`, `Cargo.lock`|Workspace members, toolchain floor, collector dependencies and `windows-sys` features, and a `[patch.crates-io]` source for `static_vcruntime` (its 3.0.0 package cannot be unpacked on Windows); one lockfile for the workspace, committed|
|`overlay/win32/src/capture.rs`|Reads JSONL v4 only. Tracks damage and `healing` separately; exposes `board` as `Placement` only in `Phase::Capturing`. Keeps 605 s of game time for the chart, including a baseline at or before the cutoff when available. Camera changes at the same game time replace the latest point. DPS/HPS use the newest sample at least 5 s earlier, else the oldest; no rate for a span under 1 s|
|`overlay/win32/src/config.rs`, `options.rs`|Widget configuration: `--config <file>` reads the same camelCase JSON object the GUI saves as `overlay`. Merge partial objects over defaults, then clamp. `meter` (damage meter), `status` (status line) and `curve` (chart) have positions as fractions of the available game client area; `heads` (operator labels) follow tiles and have no position of their own. Each has scale, opacity, background and text styles|
|`overlay/win32/src/view.rs`|Pure widget layout: builds a `Picture` of drawing `Op`s; `Measure` supplies text widths. `view::head` lays out one chosen figure per line: Damage and Share use `text.rs`; DPS and HPS keep their abbreviations in both languages. Names form one column, values start at the same point in the next, and the whole label is centered over the operator. Builds and tests on any host|
|`overlay/win32/src/paint.rs`|GDI draws opaque over the background color. Only pixels matching that color exactly take its alpha; bake widget opacity into every premultiplied pixel. Keep alpha at least 1 for Wine with xwayland-satellite, which draws alpha 0 as black. On Windows, clear covered pixels to zero after premultiplication|
|`overlay/win32/src/game.rs`|On Windows, show widgets when the game is visible, not minimized or cloaked, even without focus. `covering` enumerates windows above the game once per tick; normal visible windows count by their visible frames, excluding minimized windows and layered click-through windows. Hide the widgets if the game is not in the Z order. Never reorder against other windows: `SetWindowPos` with an elevated `hWndInsertAfter` can fail with error 5. Never make the game an owner either, which would share its input queue. Under Wine keep foreground gating outside edit mode and pointer gating when mapping|
|`overlay/win32/src/widget.rs`|One layered window per widget or label. Normally click-through; placed widgets use mouse capture for dragging in edit mode (`windows-sys` feature `Win32_UI_Input_KeyboardAndMouse`). `widget::Input::Press` carries the `WM_LBUTTONDOWN` position relative to the widget's top-left corner: the drag offset|
|`overlay/win32/src/camera.rs`|Project the Arknights-Tile-Pos tile model (MIT) through the latest verified camera for the displayed formation, hiding off-screen tiles. Only on `act3autochess` maps of 55 × 36 tiles and client areas at least as wide as 16:9. Only when the pose is absent, use `VIEWS` if every unit fits one area: home rows 28–35 or 1–4 (cols 38–44); panorama rows 13–20 or 23–26 (cols 19–35). Never carry a previous camera across frames|
|`overlay/win32/src/app.rs`|Collector child lifetime, game window lookup, focus and pointer checks, Windows tray, stdin reader thread for `options::Command`. Edit mode shows enabled placed widgets with a border and name, using `Board::sample()` if empty. On Windows the held widget follows the pointer. Under Wine on Linux its window stays put; a click-through copy (`Game.ghost`) follows the pointer and the widget moves there on release. Xwayland reports the pointer as the position of the window under it plus the pointer's position within that window. Moving the window under a held button also moved the reported pointer, sending the widget far ahead of the mouse. Drag reports only changed position fields; wheel scaling (factor 1.1 per notch) reports only `scale`. The line includes the last applied form revision, e.g. `layout {"revision":3,"layout":{"meter":{"x":0.2}}}`. Label windows are pooled and placed each tick; they are not draggable|
|`gui/src-tauri/src/main.rs`, `error.rs`, `locale.rs`|Tauri commands return typed `Error`s. `start_overlay` sends the saved configuration with `update`; `save_settings` writes the file before sending `update` to a running overlay (`Error::OverlayConfig` on send failure). `set_overlay_edit` sends the edit command (`Error::OverlayEdit`); `overlay_status` reports `OverlayStatus::Running { editing }`, or a flattened `Exited(Exit)` once the overlay has exited, with that exit's id, version, OS, expected collector path, the program the GUI started and its arguments, exit code and message. The Overlay page builds the troubleshooting report from those facts in `gui/src/report.ts` only when the user copies it, for every error exit including one with no exit code or message; `copy_text` puts that text on the clipboard through `tauri-plugin-clipboard-manager` from Rust only, so the WebView needs no clipboard permission. `Session.lifecycle` holds the overlay's stdin (`launcher::Input`) and serializes start, stop and stdin commands; `Session.overlay` is locked briefly for polling; `Session.language` holds the latest language, which whoever gets `lifecycle` applies. Other commands: `load_settings`, `stop_overlay`, `system_languages`, `operator_table`, `save_operators`. Exit stops the overlay; `tauri-plugin-single-instance` brings the first GUI forward on a second start|
|`gui/src-tauri/src/settings.rs`|`Settings.overlay` is an opaque `serde_json::Map`. `save_settings` compares placed `x`, `y`, `scale` to `base`: unchanged fields stay as they are on disk and are omitted from live updates. `Session.settings` serializes writes and notifications; its `LayoutOrder` ignores a report's field if a newer form save changed that field. Accepted changes merge into `settings.json` under `overlay.widgets`. The GUI receives all saved layout changes in order through `overlay-layout`; overlay report write failures emit `overlay-layout-error`|
|`gui/src-tauri/src/launcher.rs`|Pipes stdout to a reader thread for `layout` lines. After the child exits, Stop waits up to `LAYOUT_DRAIN` (2 s) for the reader. Windows: start suspended in a kill-on-close job; Stop ends the job until no process remains. Linux: locate the Proton session of the one `Arknights.exe` process this user owns (`proton::own`; other users' processes are ignored); started processes carry `ARKNIGHTS_DAMAGE_GUI=<GUI pid>`. Only end overlay and collector processes (by file name, including copies in other folders) of this GUI or a GUI that is gone, never shared Wine processes such as `wineserver`|
|`gui/src/overlayConfig.ts`, `gui/src/components/`|Mirror `config.rs` defaults; `fillOverlay` fills partial settings for display. Settings > Overlay lists widgets and has the retention slider (`OverlaySettings`, `TextStyleFields`, `ColorField`, `StatFields`, `WidgetSlider`). `stores/settings.ts` applies layout changes to saved and draft settings; the Control page's edit-mode switch uses `stores/overlay.ts`|
|`gui/src/`|Vue app: navigation drawer, overlay control page, settings tabs, language menu, Material 3 colors from a seed (`theme.ts`); `i18n.ts` sets up vue-i18n and Vuetify's adapter, detects the system language, and translates command errors; `stores/operators.ts` downloads the operator name table at startup and on demand|
|`gui/src-tauri/src/operators.rs`, `gui/src/stores/operators.ts`, `tauri.conf.json`|Operator name table updates. The WebView downloads MAA's `battle_data.json` from GitHub, then jsDelivr, then the custom URL, with `fetch(url, { cache: 'no-cache' })`: raw.githubusercontent.com hides `ETag` from scripts and refuses CORS preflights, so the WebView revalidates its own cached copy instead. `save_operators` writes it atomically to the app data directory only if it has `char_` entries with names and differs from the saved copy. A table over 8 MiB (`operators::MAX_BYTES`) is `Error::OperatorsTooLarge` and a name over 64 characters counts as missing; the store's `download` stops receiving at the same size, and the overlay's `names.rs` applies the same two limits. `operators::current` picks the table for `operator_table` and `start_overlay`: the downloaded copy, else the bundled one, passing over and reporting damaged ones. The CSP's `connect-src` allows `https:` for this and must keep `'self' ipc: http://ipc.localhost`, or `invoke` breaks|
|`overlay/win32/src/text.rs`, `names.rs`|Overlay text in English and Simplified Chinese, translation of the collector's fixed lines, `--lang` codes, Windows display language detection; operator names from `battle_data.json` (`name`, `name_en`, `profession` of `char_` entries, read field by field so an entry of another shape is skipped rather than failing the file, as the GUI's check does; a name shared across classes gets the class, e.g. `Amiya (Guard)`). The overlay never exits over its names: `names::load` tries `--operators`, then the bundled table, then codenames, passing over a table that cannot be read or names no operator (the GUI's rule too) and reporting it on stderr|

## Runtime/Tooling Preferences

- Rust 1.90+ (`rust-version`), edition 2024, Windows x64 MSVC toolchain, PowerShell 7. Always pass `--locked`.
- Collector dependencies: `windows-sys` 0.61 (only under `cfg(windows)`), `serde` (derive), `serde_json`, `ctrlc`. There are no dev-dependencies. Prefer enabling another `windows-sys` feature in `Cargo.toml` over adding a crate. Tauri and its dependency tree belong to `gui/src-tauri` only; its plugins are `tauri-plugin-single-instance` 2.x, which uses the session D-Bus on Linux, and `tauri-plugin-clipboard-manager` 2.x, used only from Rust (`copy_text`): in a live test under niri, WebKitGTK's `navigator.clipboard.writeText` resolved but the text never reached the clipboard, while the plugin's write did. Downloads happen in the GUI's WebView, which brings its own TLS and proxy handling; add no Rust HTTP client.
- GUI frontend: Bun only (no npm or pnpm), `gui/bun.lock` committed. ESLint checks correctness and oxfmt formats (`bun run format`). TypeScript stays on 6.x because vue-tsc and typescript-eslint need its JavaScript API. Keep `@tauri-apps/api` and `@tauri-apps/cli` on the same minor version as the `tauri` crate; the Tauri CLI refuses to build otherwise. vue-i18n runs in Composition API mode and drives Vuetify's own texts through Vuetify's vue-i18n adapter.
- Default output is `%LOCALAPPDATA%\ArknightsDamageCollector\captures`. Never commit captures, and do not run other tools that read the same game process at the same time.

## Testing & QA

- Collector: list the built-in unit tests with `cargo test --locked -p arknights-damage-collector -- --list`; pass a test name or module to filter. Overlay tests on any host: `capture::tests`, `config::tests`, `view::tests`, `camera::tests`, `names::tests`, `options::tests`, `text::tests`; `app::tests` is Windows-only. GUI settings, system language, name table and Proton session tests run on Linux (`settings::tests`, `locale::tests`, `operators::tests`, `launcher::proton::tests`). Test names are behavior sentences, e.g. `rejects_clock_or_object_changes_during_counter_read`.
- Run `qmltestrunner -input overlay/quickshell/tests` with Qt Quick Test to check the Quickshell damage meter without niri or the game.
- Fixtures:
  - `battle::tests::Scene`: a sparse byte-map `Memory` where missing bytes are errors, not zeros. `Scene::board` adds a map and units for tests of live slots, tile lookup and board omission without losing counters. `Racing` mutates reads after fetching damage; `Denied` always returns `PermissionDenied`.
  - `record::tests`: uses a pid/time-named temp directory and removes it at the end.
  - `uac::tests`: a real same-process local named pipe, plus an in-memory packet parser.
- No test launches the game, prompts for UAC, or needs admin rights or the network.
- Not covered offline: live layout compatibility, publisher verification against the real client, cross-process elevation, and the `worker::serve` loop. Real capture and settlement require an authorized live match; passing offline tests is not acceptance.
- When touching the relevant paths, cover:
  - Reads that change mid-read, and malformed frames.
  - Round changes, settlement, and carry-forward.
  - JSONL flushing.
  - UAC trigger conditions.
  - Truncated or oversized IPC packets.
- There is no coverage threshold and no CI.
