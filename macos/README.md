# macOS real-time DPS / HPS (existing client)

English | [简体中文](README.zh-CN.md)

The shared Vue/Vuetify/Tauri frontend runs on Apple Silicon. Native AppKit windows provide the damage meter, status and chart. The bridge reuses the verified local 2.8.01 game copy. Windows and Linux/Proton use the same Live page with manual startup and data from the Win32 overlay.

## Use

Open **Arknights Damage Collector.app** to validate the existing components, launch the game and connect the collector automatically. If the same copy is already running, the app connects to it. Enter Garrison Protocol to see live statistics without importing a file. The SDK reuses its own login state in the existing private container; the app does not copy or export credentials.

- **Pause / resume collection** stops or resumes the reader, preserving cumulative damage/healing and resetting recent DPS/HPS windows.
- **More actions → Show game** brings the existing game forward while preserving pause, errors and blocked states.
- **More actions → Stop statistics and overlay** ends collection and closes the widgets.
- **Closing the statistics window** stops its reader and leaves the game running.
- **Settings → Overlay** shares all four widgets, result retention, fields, fonts, colors, opacity and scales with Windows. Save applies widget settings immediately. Language changes also apply immediately; changing the capture directory or updating names takes effect after restarting the overlay.
- **Edit overlay** on the toolbar shows enabled meter/status/chart panels, with explicitly labelled examples when no battle data exists. Drag to move and scroll to scale; each change is saved automatically. Choose **Done editing** to restore click-through behavior.
- **Settings → Overlay → Docking** applies separately to the meter, status and chart. They start inside the game window. Choose left, right or automatic, or drag past either side in edit mode. Drag back inside to undock. Selecting **Inside game window** restores the saved inside position. If space is tight, panels switch sides or use a compact layout. If neither side fits, they temporarily move inside. Dragging a compact panel back inside restores its full size and keeps the saved scale.
- **More actions → Reset positions only** undocks the meter, status line and chart and returns them to their original positions inside the game window. Scale, styling and visibility settings stay unchanged.
- In Settings → Overlay, **Restore overlay defaults** resets all settings on that tab, including retention, visibility, positions, scales, styles and displayed fields. Choose **Undo** in the notification to revert the reset. Both actions save automatically and apply to a running overlay immediately. Language, capture directory and operator name settings stay unchanged.

Layout updates share upstream revision numbers and per-field merging: form saves preserve positions and scales the form did not edit; drags report only changed coordinates and scrolling reports only scale. Late layout events cannot replace newer form edits, and events from a previous process cannot affect a restarted overlay.

Between battles, the native meter retains the last observed rolling DPS/HPS and labels it **Last battle**, matching Windows retention. It does not add chart samples while waiting. The shared live table retains cumulative totals and battle averages; its recent-rate fields remain unavailable outside live collection. Starting the next battle resets the previous result, and a nonzero retention setting can hide the native meter earlier. Recent rates require at least one observed game second on both platforms.

Panels follow the game window and normally show only while the game is in front; they never activate it. The chart supports DPS, HPS or cumulative damage, per operator or in total, over 10–600 game seconds. Unknown rates remain gaps. Native text rendering and the edit header differ from Win32; the shared settings and statistics have the same meaning.

The 2.8.01 Mac source can identify a map side and character key, but cannot verify who owns each deployed card. The bridge hides unverified operator labels even when the key matches a row. The meter, chart and Windows labels are unaffected. Position data is excluded from macOS JSONL captures.

Damage, healing and the battle clock are validated before optional board positions are read. A battle-state change during the placement read discards only placement and retains the already validated statistics, so label-read failures do not discard the entire damage frame.

Live rendering consumes the collector pipe through the native bridge and Tauri Channel; it never reads saved capture files. The previous AppKit app is retained as a fallback. Only one statistics app may collect at a time.

Startup does not create, sign or update a game copy, install services or scheduled tasks, or require administrator commands. Missing or mismatched components produce an error without automatic client repair. This build covers machines with an existing working copy; it is not a fresh-user installer. Performance diagnosis is outside this revision's scope; game lag is not claimed fixed.

## Isolation

The existing client remains at `~/Library/Application Support/ArknightsDamageCollector/Game/ArknightsDamage.app`, with container identifier `local.arknights.damageprobe.catalyst.20261207` and its existing read-only resource sharing. Normal GUI startup does not change the client executables or signatures and does not download the full resource set again.

That client is a modified copy of the game, not the official app. `Preparation.swift`, kept in this repository but not built into the app, made it from the official iOS client installed on the Mac: it copied the app bundle without the encrypted main executable (`Arknights`), `_CodeSignature`, `SC_Info`, the provisioning profile and plug-ins, changed the bundle identifier, adapted the framework binaries to run on macOS, added this project's own launcher (`GameLauncher.m`, `GameWindowLayout.m`) and resource library (`ResourceView.c`), and ad-hoc signed the result with app sandbox and `get-task-allow` entitlements. The last one is what lets the reader read the copy's memory. Modifying and re-signing a copy of the client goes further than reading a process and may violate the game's terms of service; the official app and its container are only read. This repository contains no game files.

Startup validates fingerprints, identifier, version and signatures, and connects only to the exact expected client path. The build excludes `Preparation.swift`, `GameLauncher.m`, `GameWindowLayout.m` and `ResourceView.c`. By default it compiles the metrics reader from source and signs it with only `com.apple.security.cs.debugger` from `macos/entitlements/collector.plist`, then records its fingerprint in the package manifest; when `DPS_EXISTING_RESOURCES` is provided, it verifies that existing reader and manifest first before recompiling with the same entitlement. The existing installed reader and client are not changed by the build. The collector exits with code 66 when read-only access is unavailable.

## Statistics

Average DPS/HPS divides cumulative damage/healing by **in-game battle time**, not wall time or deployment time. Recent rates retain the nearest observed baseline at or before five game seconds ago, matching the upstream window; pause, disconnect, delay or insufficient samples leave them blank. Healing never contributes to DPS, and healing-only operators are included. Missing healing remains unavailable rather than becoming zero. Recent aggregate HPS requires an observed baseline for every displayed operator. Duplicate operators share their character counter. The Mac source cannot verify player attribution, so the meter and chart display **Attribution unknown**. Totals may include teammates. Healing follows the client counter; whether it includes overhealing remains unverified.

Sampling is every 500 ms. Preparation is distinguished from battle, and a newly observed battle clears the previous display before its first damage/healing counter arrives. Cumulative snapshots are never summed and missing counters are never filled with zero. Clock, battle identity or counter resets create a new group. Group numbers are observation groups, not in-game round numbers. Without an observed ended flag, the previous round is labelled as last observed; only an ended flag produces an ended label. Carried-forward settlement counters are labelled separately. Final settlement capture is not guaranteed.

A change to the set of operator counters restarts the team window. After a full game second of comparable observations, the team and new operator have measurable rates again. Existing operators keep their individual history. A missing healing value breaks only the affected healing windows.

The UI distinguishes waiting, live collection, a stationary game clock, delayed data and connection errors. Disk writes run off the UI thread and processing/render queues are bounded. Files in `~/Library/Application Support/ArknightsDamageCollector/Captures` use JSONL v2 when healing is present, otherwise v1, and mode 0600; see the [format description](../README.md#jsonl-v1v2-macos-metrics). Each attachment receives a new `capture_id`; resuming in the same window may retain the current group. Never sum cumulative snapshots across files. Up to 50 group summaries remain in memory; the table displays the latest group.

## Build and validation

Building the shared frontend and macOS DMG from source requires an Apple Silicon Mac, Xcode Command Line Tools, Rust 1.90+, and Bun 1.4+ (for the current upstream lockfile); no pre-installed app copy is required to build:

```sh
bash scripts/dist-macos.sh
bash macos/build-tauri.sh
cargo test --locked -p arknights-damage-overlay -p arknights-damage-gui
cargo clippy --locked -p arknights-damage-overlay -p arknights-damage-gui --all-targets -- -D warnings
bash macos/bridge-tests/run.sh
bash macos/overlay-tests/run.sh
```

`scripts/dist-macos.sh` builds a self-contained Apple Silicon DMG in `dist/` (`ArknightsDamageCollector-<sha12>-macos-arm64.dmg`) with `arknights-damage-gui`, `NativeBridge`, and `DamageCollector` in `Contents/MacOS/` and static runtime data, fresh MAA `operators.json`, `LICENSE`, `THIRD-PARTY-NOTICES.txt`, `THIRD-PARTY-LICENSES.txt`, and `MAA-OPERATORS-LICENSE.txt` in `Contents/Resources/`. Only `DamageCollector` receives `com.apple.security.cs.debugger` from `macos/entitlements/collector.plist`; `NativeBridge` and the outer `.app` carry no extra entitlements. After creating the DMG, `scripts/verify-macos-dmg.sh` mounts it read-only to verify Mach-O architecture, strict code signatures, entitlements, `0644`/`0755` permissions, licenses, and `--check-package`.

`bash macos/build-tauri.sh` builds `target/release/bundle/macos/Arknights Damage Collector.app` for local iteration without installing over any existing app. Checking the local client copy during a build and pinning a specific client launcher hash are separate mechanisms:

- **Default build** (neither `ADC_CHECK_EXISTING` nor `DPS_EXISTING_RESOURCES` set): generates `existing-runtime.json` without `launcherSHA256` and runs `--check-package` only. At runtime, the app still validates the client path, bundle identifier, version `2.8.01`, `global-metadata.dat` SHA-256, deep code signature, and `DamageCollector` SHA-256/signature, but does not lock a specific `Arknights` launcher binary hash.
- **Local client check only (`ADC_CHECK_EXISTING=1`)**: runs `--check-existing` during the build to verify the local installed client copy against the checks above, without writing `launcherSHA256` into `existing-runtime.json`.
- **Source manifest with `launcherSHA256` (`DPS_EXISTING_RESOURCES=<dir>`)**: validates the source `existing-runtime.json` and collector, runs `--check-existing`, and preserves `launcherSHA256` in the newly built manifest only when the source manifest already carries a non-empty `launcherSHA256` (which also pins that launcher binary at runtime).
- **Source manifest without `launcherSHA256` (`DPS_EXISTING_RESOURCES=<dir>`)**: validates the source manifest and collector and runs `--check-existing`, but leaves `launcherSHA256` unset.

End users open the built `.app`; developer tools are not required at launch. Verification of an ad-hoc preview DMG does not substitute for live verification of a final signed/notarized distribution DMG, which must be validated separately against its final SHA-256.

For repeat Tauri builds, keep the same trusted checkout, `gui/node_modules`, `macos/build/tauri` and Cargo target directory. If you set `CARGO_TARGET_DIR`, the `.app` is under `release/bundle/macos/` in that directory. Type checking and linting still run with local caches. The bridge is reused only when its Swift inputs, compiler arguments, toolchain, SDK and signed bytes match. Identical frontend assets and unchanged runtime trees retain their timestamps. On a clean checkout, run `bash macos/prepare-tauri.sh --native-only` (or `bash scripts/dist-macos.sh` / `bash macos/build-tauri.sh`) before `cargo test --locked -p arknights-damage-gui`, because `tauri.macos.conf.json` expects `macos/build/tauri/MacOSRuntime/` to exist.

A cache hit does not replace verification. Tauri checks helper signatures and runs `--check-package` before publishing the runtime and again inside the signed app (plus `--check-existing` when `DPS_EXISTING_RESOURCES` or `ADC_CHECK_EXISTING=1` is set).

Use `time bash macos/build-tauri.sh` for total elapsed time. The `[package]` Tauri build time includes native preparation, frontend build and Cargo (see Cargo's `Finished` line). Do not add these times twice. App bundling, signing and final checks are timed separately.

`tauri.macos.conf.json` adds the native bridge and metrics reader only to macOS bundles. Windows and Linux retain their packaging configuration and the GUI passes `--live` to the overlay. In development, first run `bash macos/prepare-tauri.sh --native-only`, then `cd gui && bun run tauri dev`.

The prior AppKit app remains buildable with `bash macos/build.sh`; its model and UI checks remain available via `ArknightsDPS --self-test` and `bash macos/ui-tests/run.sh`. The AppKit build follows the system language (Chinese or English) and uses the same current reader build and manifest checks as Tauri. A standalone binary supplied via `DPS_EXISTING_COLLECTOR` is rejected. Use `DPS_EXISTING_RESOURCES` for a verified runtime directory.

The commands above check the bridge, corrected settlements, sampling gaps, native widgets and shutdown. Run `cd gui && bun test tests` for startup, history, sorting, retention and diagnostic regressions. Automated checks use synthetic inputs or test-owned processes.

Windows subscribes at launch and starts the overlay on demand. Pausing the display leaves JSONL recording active. Cross-compilation and simulated IPC tests leave native Windows/WebView2 rendering and process behavior unverified. The live observations below refer to earlier builds.

The previous native widget build was installed and its shared settings, restart persistence, edit preview, drag and wheel scaling exercised. The rebased bundle subsequently ran a real battle on 2026-12-11 and observed 4,190 damage and 1,276 healing at 41.13 game seconds. That run did not capture an ended marker, and its three screenshots were taken after the round; they do not prove continuously changing live figures. The subsequent post-battle rate-retention correction has passed source tests and a bridge build but has not replaced the running bridge. Native curves and head labels still require separate live acceptance.

Live Garrison Protocol validation on 2026-12-10/11 captured two original screenshots of the shared frontend in the same group: damage increased from 4,790.31 at 40.33 game seconds to 5,855.12 at 59.30 seconds; average DPS changed from 118.77 to 98.74, and recent DPS from 413.14 to 17.18. All displayed values match the corresponding accepted snapshots. The first group contains 41 snapshots. A second group starts at 522.96 without adding the previous group and reaches a last-observed 25,343.34 across 42 snapshots. Neither group contains an ended flag, so these are not final settlement totals. Deployment was assisted manually; subsequent collection continued in the background. This live run covers Varkis physical damage and a zero-damage Matterhorn row; other damage categories still require live coverage.

Model/UI tests use synthetic data and test-owned processes without opening the game. Earlier AppKit live testing on 2026-12-09 observed two groups with changing damage and matching live UI: last-observed totals were 20,185.39 and 24,812.71; the second started at 492.96 without adding the first. No ended flag was observed, so these are not claimed as final settlement. Startup, SDK login reuse, pause/resume, showing the game while paused, and reader-only shutdown were exercised. That AppKit build captured another live group ending at a last-observed 25,198.01, bringing the total to three groups and 179 valid snapshots, and exercised pause and reconnection during battle. That earlier live coverage includes Varkis physical damage; synthetic multi-operator and damage-category tests do not substitute for additional live coverage.

Test host: Apple Silicon, macOS 26.5; deployment target: macOS 13. Other hosts, fresh-user installation, other game builds and public distribution signing/notarization are unvalidated. Operator names and licenses: [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
