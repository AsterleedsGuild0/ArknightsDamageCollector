# Repository Guidelines

## Project Overview

`arknights-damage-collector` is a Windows x64 Rust CLI. It reads cumulative per-operator damage in the garrison protocol mode (卫戍协议, `AutoChessGameMode`) from the official Arknights PC client through read-only process memory, then appends validated snapshots to local JSONL. Only client data layout `2.8.01` is supported (`record::LAYOUT = "windows-pc-2.8.01"`). Out of scope for the collector: per-hit events, overlays, packet capture, memory writes or injection, protection bypass, healing, leaderboard and teammate damage.

The repo is a Cargo workspace: the collector at the root, the Win32 overlay `overlay/win32`, and the Tauri GUI `gui/src-tauri`. The GUI starts the overlay with its saved settings, and the overlay starts the collector and reads its JSONL; neither reads the game's memory. The overlay only queries the game's window and image name; on Linux the GUI reads the game's `/proc/<pid>/comm` and `/proc/<pid>/environ` to join its Wine session. The only network access is the GUI's HTTPS download of the operator name table, MAA's `battle_data.json`.

## Architecture & Data Flow

Single binary crate. All modules are declared in `src/main.rs`, and shared items are `pub(crate)`.

1. `collect()` first exits with `check_integrity` if the process runs below medium integrity (`uac::below_medium_integrity`), where a game started as administrator never shows up. It then polls every 500 ms with `thread::park_timeout`. `windows::discover()` returns `Target::{Idle, MultipleGames, Game(pid)}` by exact `Arknights.exe` basename. It never chooses between multiple clients.
2. `Monitor::step()` is the state machine. It returns a `Status`, which is printed only when it changes. For a new PID, `Game::attach()`:
   1. Opens a limited query handle.
   2. Checks the image basename, the x64 PE32+ headers, and the Authenticode publisher `Shanghai Hypergryph Network Technology Co., Ltd.`.
   3. Opens a `PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ` handle and uses `CompareObjectHandles` to guard against PID reuse.
   4. Locates the sibling `GameAssembly.dll` image.

   Each new attachment gets `stream_id += 1` and a fresh `RoundHistory`.
3. `worker::sample()` calls `Decoder::sample(&impl Memory, Image)`, which returns `Snapshot::{Waiting, Live(Frame, Phase)}`. `worker::classify()` maps the result to a `worker::Message`. `Phase` is `Battle` or `Preparation` (which includes events), read from `BattleController.<playerSide>k__BackingField` because the battle clock restarts for both. It only picks the status line (`Status::Starting`/`Capturing` or `Status::Preparing`), which the overlay follows; it is never written to JSONL.
4. `Message::Frame` goes through `RoundHistory::observe()`, which deduplicates frames and carries counters forward at settlement, then to `Recorder::append()`.
5. Elevated path: `uac::Session::launch()` starts the same executable with `ShellExecuteExW("runas")` and the hidden arguments `--uac-reader <token> <parent_pid> <game_pid>`. The child runs `worker::serve()` and streams `Message`s over a named pipe. The parent drains up to 8 messages per tick. **Only the parent writes files.**

Error outcomes are decided by `io::ErrorKind` and raw Win32 codes:

|Condition|Outcome|
|---|---|
|`Unsupported` from attach or sampling|`Monitor::reject()`: the PID stays `Status::Locked` until the client is gone or a different PID appears|
|`InvalidData`, `UnexpectedEof`, Win32 `299`/`487`/`998` while sampling|`Message::InvalidFrame`, then `Status::Rechecking`; nothing is written|
|`Snapshot::Waiting` or attach `Ok(None)`|`Status::Loading`; retry on the next tick|
|Stage `open_read_handle` with raw Win32 `5`|The only UAC trigger: the process must not already be elevated, and the UAC policy must allow it; otherwise fatal|
|Anything else, including UAC cancel `1223`|Fatal: `run()` returns the error and the process exits with code 1|

JSONL v1 rules (`src/record.rs`, `README.md`):

- Each line is a cumulative snapshot, not a delta. Group lines by `(capture_id, stream_id, round_marker)`; the last line in a group is the observed damage. Never sum frames.
- `round_marker` is decoder-internal. It increments when the battle identity changes or the frame or time goes backward; it is not the in-game round number.
- `counters_carried_forward: true` marks an ended frame whose counter table had disappeared. Its counters are copied from the last frame of the same round. A later non-empty settlement can correct it.
- Never fill missing data with zeros. The format is platform-independent; a field change is a schema change, so bump `schema_version` and update the field table in both `README.md` and `README.zh-CN.md`.

## Key Directories

- `src/`: all collector code. Unit tests live in `#[cfg(test)] mod tests` at the end of each file.
- `gui/`: Tauri 2 configuration GUI (Bun, Vue 3, TypeScript, Vuetify `md3` blueprint, Pinia, vue-i18n). `gui/src-tauri` is the crate `arknights-damage-gui`: settings JSON in the app config directory, the operator name table in the app data directory, and the overlay launcher (directly on Windows; on Linux inside the running game's Wine/Proton session), which always passes `--allow-uac`. The frontend lives in `gui/src`; its text is in `gui/src/locales/`.
- `overlay/`: experimental overlays outside the collector build: `win32/` (crate `arknights-damage-overlay`: starts the collector as a child process in a kill-on-close job and exits with its exit summary if it exits, follows its JSONL capture, and draws a click-through layered panel over the game; `src/capture.rs` clears the panel when the collector reports a battle starting and keeps a finished battle's damage until then, or for `--keep` seconds; its text is in `src/text.rs`, and `src/names.rs` reads operator names from `--operators` or `operators.json` next to it; `cargo test` runs its capture, name and language tests on any host), `quickshell/shell.qml` (niri layer-shell overlay that reads JSONL captures), `win32-probe/` (standalone crate testing layered windows, excluded from the workspace), and `proton-run.sh` (runs a Windows executable in the running game's Proton session). Usage is in each file's header.
- `scripts/dist-linux.sh [dir]`: builds the Linux distribution (Linux GUI, Windows overlay and collector cross-built with a pinned, checksummed llvm-mingw it caches in `~/.cache/adc-toolchain`, `libunwind.dll`, a fresh `operators.json`) into `dist/` or `dir`, replacing files by rename only after every step succeeded.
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

From Linux, `cargo build --locked --release --target x86_64-pc-windows-gnullvm -p arknights-damage-collector -p arknights-damage-overlay -p arknights-damage-gui --features tauri/custom-protocol` cross-builds all three with an llvm-mingw toolchain (set `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` to its `x86_64-w64-mingw32-clang` and put its `bin` on `PATH`; build `gui/dist` first; without `tauri/custom-protocol` the GUI is a dev build that loads `http://localhost:5173` instead of embedding `gui/dist`); `scripts/dist-linux.sh` does this for the overlay and collector. These builds load `libunwind.dll`, and the GUI also `WebView2Loader.dll`, from next to the executable; release builds use the MSVC toolchain.

## Code Conventions & Common Patterns

- Use rustfmt defaults: `snake_case` for functions and fields, `PascalCase` for types. Small private helpers have short names (`require`, `invalid`, `unsupported`, `owned`, `wide`, `stage`). Do not add `anyhow` or `thiserror`.
- **Errors**: use `io::Result` everywhere. Behavior depends on `ErrorKind` and `raw_os_error()`, so never stringify an error before it is classified (`AttachFailure::should_request_uac`, `worker::classify`). Add context with `stage("snake_case_stage", err)`, for example `discover_process`, `open_read_handle`, `sample_frame`, `write_capture`, or `uac_channel`. Worker failures cross IPC as `Message::Failure { stage, os_error, detail }`.
- **Decoder validation** (`src/battle.rs`):
  - `require(cond, "static reason")` produces `InvalidData`.
  - Check every pointer with `pointer()` (range and 8-byte alignment) and every managed object by IL2CPP class name and namespace.
  - Use bounded fixed buffers (`MAX_ROWS = 128`, `MAX_KEY = 110`).
  - After decoding, re-read the reference chain, list headers, state, and clock to reject frames that changed during the read.
  - Malformed data is never `Waiting` and never zero.
- **Layout constants**:
  - `ROOT_RVA` and the field offsets at the top of `src/battle.rs` belong to client `2.8.01`. Change them together with `record::LAYOUT` and the supported version in `README.md` and `README.zh-CN.md`.
  - Damage slots are physical `1`, arts `2`, true `3`, and elemental `5`; slot `4` is healing and slot `0` is ignored.
  - Only `char_` keys are kept.
- **`unsafe`**: allowed only at Win32 call sites. `src/windows.rs` annotates each block with `// SAFETY:`; `src/uac.rs` and most of `single_instance()` in `src/main.rs` do not. Wrap new handles in `OwnedHandle` immediately (`uac::owned`). Other resources use RAII guards (`TrustState`, `ComApartment`, `SecurityDescriptor`).
- **Concurrency**: synchronous, single-threaded, bounded polling. `POLL_INTERVAL` (500 ms) is defined in both `main.rs` and `worker.rs`. The elevated path drains 8 messages per tick, and IPC reads are bounded per poll. Add no async runtime, DI framework, or extra threads; the only other thread is the `ctrlc` handler.
- **Injection seams**: `battle::Memory`, the `send` closure of `worker::serve`, and the `is_elevated` closure of `Consent::may_launch`.
- **State**: keep state in explicit enums and small structs (`Status`, `Source::{Local, Elevated}`, `Attached`, `Consent(bool)`, `Decoder { last, round }`, `RoundHistory { last }`). Extend these instead of adding loose flags.
- **Language**: docs come in pairs. `README.md` and `AGENTS.md` are English; `README.zh-CN.md` and `AGENTS.zh-CN.md` are Simplified Chinese. When you change one, update its counterpart in the same change. Code, comments, CLI help, and console text are in English. Keep commands, paths, and identifiers in their original form.
- **Interface text**: the GUI and the overlay show English and Simplified Chinese; add every new string to both. GUI text lives in `gui/src/locales/` (`en.ts` is the fallback, and `zh-CN.ts` is type-checked against it). GUI commands reject with an `Error` kind from `gui/src-tauri/src/error.rs`, which the frontend translates; only the system's own description (`detail`) is shown as is. Overlay text lives in `overlay/win32/src/text.rs`; its CLI usage and option errors stay English. The GUI detects the system language with `detectLocale` from the backend's `system_languages` (`locale.rs`: the Windows display languages, or on Linux `LANGUAGE`, then `LC_ALL`, `LC_MESSAGES` or `LANG`), not from `navigator.languages`, which WebKitGTK cuts to one entry. It starts the overlay with `--lang` set to the language it shows and sends every later change as a `lang <code>` line on the overlay's stdin; only an overlay started without `--lang` detects the Windows display language itself (`Lang::detect`, the same rule: Simplified Chinese for Chinese tags other than Hant or TW/HK/MO, otherwise English). The collector's output stays English; the overlay translates its fixed lines (`Status::message`, and the low-integrity, single-instance and UAC-cancel errors) by their text in `text.rs`, and tells battles from preparation by them in `capture.rs` (`Phase::of`), so change them together. Operator names are data, not code: a copy of MAA's `battle_data.json` that the GUI downloads and passes with `--operators`, or the `operators.json` a release ships next to the programs; an operator missing from it shows its codename.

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
- **Recording**: the recorder creates `<epoch_nanos>-<pid>.jsonl` with `create_new` (never overwrite) on the first accepted observation. It writes one JSON object, a newline, and a flush per line.
- **Single instance**: enforced by the `Local\ArknightsDamageCollector` named mutex.

## Important Files

|Path|Role|
|---|---|
|`src/main.rs`|Platform gate, argument parsing, `run`/`collect` loop, `Monitor`, `Consent`, single-instance mutex|
|`src/windows.rs`|Process discovery, client identity (PE, Authenticode), `Game` attach, `Memory` impl via `ReadProcessMemory`|
|`src/battle.rs`|Layout constants, `Memory` trait, `Decoder`, structural and stability validation|
|`src/worker.rs`|`Message` wire enum, `sample`/`classify`, elevated `serve` loop|
|`src/uac.rs`|Elevation check, `runas` launch, named pipe and ready event, handshake, packet framing|
|`src/record.rs`|`Frame`/`OperatorDamage`, `RoundHistory`, `Recorder`, JSONL v1 `Entry`|
|`README.md`, `README.zh-CN.md`|User docs (English, Simplified Chinese): usage, UAC behavior, JSONL v1 field table; keep in sync|
|`AGENTS.md`, `AGENTS.zh-CN.md`|These guidelines (English, Simplified Chinese); keep in sync|
|`Cargo.toml`, `Cargo.lock`|Workspace members, toolchain floor, collector dependencies and `windows-sys` features, and a `[patch.crates-io]` source for `static_vcruntime` (its 3.0.0 package cannot be unpacked on Windows); one lockfile for the workspace, committed|
|`overlay/win32/src/app.rs`|Overlay lifecycle: collector child (the overlay exits when it does), the stdin reader thread for `lang` commands, game window lookup, panel visibility (topmost; on Windows while the game is on screen, active or not, with the parts that normal windows in front of the game cover painted transparent from `game::covering`; under Wine only while the game is active, with pointer gating), tray (Windows only). The panel never stacks itself against other windows: at normal integrity `SetWindowPos` with an elevated `hWndInsertAfter`, such as the game's own IME windows, fails with error 5. It is never an owned window either, which would share the game's input queue|
|`gui/src-tauri/src/main.rs`, `error.rs`, `locale.rs`|Tauri commands (`load_settings`, `save_settings`, `start_overlay`, `stop_overlay`, `overlay_status`, `copy_text`, `set_overlay_language`, `system_languages`, `operator_table`, `save_operators`), which reject with an `Error` kind; stops the overlay on exit. Once the overlay has exited, `overlay_status` also returns everything the Overlay page's "Copy troubleshooting info" puts into the text that `gui/src/report.ts` builds (the start's number, the expected collector path, the program and its arguments, exit code and message), so the warning, the report and the note on copying it describe the same exit; `copy_text` puts that text on the clipboard. `Session.lifecycle` is held through each whole start, stop and language switch, so a start never overlaps the end of a stop; `Session.overlay` is locked only briefly, so the sync `overlay_status` never waits on them; `Session.language` holds the latest language, which whoever gets `lifecycle` applies, so the last switch wins. `tauri-plugin-single-instance` keeps one GUI: a second start brings this window forward and exits|
|`gui/src-tauri/src/settings.rs`, `launcher.rs`|Settings JSON and its overlay options; overlay start/stop, and the overlay's stdin pipe for `lang` commands. Windows: the overlay starts suspended and runs only inside a kill-on-close job, and Stop ends the job until no process in it is left running. Linux: the Proton session lookup; started processes carry `ARKNIGHTS_DAMAGE_GUI=<GUI pid>`, and only overlay and collector processes (by file name, so also from another folder) of this GUI, or of a GUI that is gone, are ended, never shared Wine processes such as `wineserver`|
|`gui/src/`|Vue app: navigation drawer, overlay control page, settings tabs, language menu, Material 3 colors from a seed (`theme.ts`); `i18n.ts` sets up vue-i18n and Vuetify's adapter, detects the system language, and translates command errors; `stores/operators.ts` downloads the operator name table at startup and on demand|
|`gui/src-tauri/src/operators.rs`, `gui/src/stores/operators.ts`, `tauri.conf.json`|Operator name table updates. The WebView downloads MAA's `battle_data.json` from GitHub, then jsDelivr, then the custom URL, with `fetch(url, { cache: 'no-cache' })`: raw.githubusercontent.com hides `ETag` from scripts and refuses CORS preflights, so the WebView revalidates its own cached copy instead. `save_operators` writes it atomically to the app data directory only if it has `char_` entries with names and differs from the saved copy. `operators::current` picks the table for `operator_table` and `start_overlay`: the downloaded copy, else the bundled one, passing over and reporting damaged ones. The CSP's `connect-src` allows `https:` for this and must keep `'self' ipc: http://ipc.localhost`, or `invoke` breaks|
|`overlay/win32/src/text.rs`, `names.rs`|Overlay text in English and Simplified Chinese, translation of the collector's fixed lines, `--lang` codes, Windows display language detection; operator names from `battle_data.json` (`name`, `name_en`, `profession` of `char_` entries, read field by field so an entry of another shape is skipped rather than failing the file, as the GUI's check does; a name shared across classes gets the class, e.g. `Amiya (Guard)`). The overlay never exits over its names: `names::load` tries `--operators`, then the bundled table, then codenames, passing over a table that cannot be read or names no operator (the GUI's rule too) and reporting it on stderr|

## Runtime/Tooling Preferences

- Rust 1.90+ (`rust-version`), edition 2024, Windows x64 MSVC toolchain, PowerShell 7. Always pass `--locked`.
- Collector dependencies: `windows-sys` 0.61 (only under `cfg(windows)`), `serde` (derive), `serde_json`, `ctrlc`. There are no dev-dependencies. Prefer enabling another `windows-sys` feature in `Cargo.toml` over adding a crate. Tauri and its dependency tree belong to `gui/src-tauri` only; its plugins are `tauri-plugin-single-instance` 2.x, which uses the session D-Bus on Linux, and `tauri-plugin-clipboard-manager` 2.x, used only from Rust (`copy_text`): in a live test under niri, WebKitGTK's `navigator.clipboard.writeText` resolved but the text never reached the clipboard, while the plugin's write did. Downloads happen in the GUI's WebView, which brings its own TLS and proxy handling; add no Rust HTTP client.
- GUI frontend: Bun only (no npm or pnpm), `gui/bun.lock` committed. ESLint checks correctness and oxfmt formats (`bun run format`). TypeScript stays on 6.x because vue-tsc and typescript-eslint need its JavaScript API. Keep `@tauri-apps/api` and `@tauri-apps/cli` on the same minor version as the `tauri` crate; the Tauri CLI refuses to build otherwise. vue-i18n runs in Composition API mode and drives Vuetify's own texts through Vuetify's vue-i18n adapter.
- Default output is `%LOCALAPPDATA%\ArknightsDamageCollector\captures`. Never commit captures, and do not run other tools that read the same game process at the same time.

## Testing & QA

- Collector: list the built-in unit tests with `cargo test --locked -p arknights-damage-collector -- --list`; pass a test name or module as a filter to run only matching tests. Overlay: capture, name, option and language tests (`capture::tests`, `names::tests`, `options::tests`, `text::tests`); GUI: settings, system language, name table and Proton session tests (`settings::tests`, `locale::tests`, `operators::tests`, `launcher::proton::tests`); both run on Linux. Test names are behavior sentences, e.g. `rejects_clock_or_object_changes_during_counter_read`.
- Fixtures:
  - `battle::tests::Scene`: a sparse byte-map `Memory` where missing bytes are errors, not zeros. `Racing` mutates reads after fetching damage; `Denied` always returns `PermissionDenied`.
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
