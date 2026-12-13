# macOS DPS record viewer

English | [简体中文](README.zh-CN.md)

A separate Apple Silicon app for existing JSONL v1 damage records. It displays record groups, per-operator damage types and average DPS. It only reads a local file selected by the user. It contains no game-process reader, client preparation, shared-resource setup or client re-signing modules.

## Use

Open **Arknights DPS Viewer.app**, choose **打开 JSONL 记录…**, and select an existing capture. The popup selects a record group; the group last observed in the file is selected initially. The prebuilt viewer requires no Python, Rust, Xcode, administrator privileges or game-resource downloads. This is a locally signed test build; Developer ID signing, notarization and distribution testing on other Macs remain outstanding.

Groups are identified by `(capture_id, stream_id, round_marker)`. Each group displays its last cumulative snapshot; snapshots are never added together. Average DPS uses game battle time, not the operator's deployed time. A group without `ended: true` is explicitly described as the last observation, not a final settlement. Carried settlement counters retain their provenance. Missing counters or zero elapsed time produce an undefined metric displayed as “—”.

Imports run in the background and accept Windows or macOS JSONL v1 layout labels. Limits are 64 MiB per file, 64 KiB per line and 1000 groups. Malformed or incomplete files, unknown schemas and backwards clocks within a group are rejected. A failed import preserves the previous document with an explicit error message. Reopen an actively written file after it has finished writing. The viewer does not tail files or supply per-hit events.

## Build and verification

Development requires an Apple Silicon Mac with Xcode Command Line Tools. From the repository root:

```sh
bash macos/viewer/build.sh
```

The app and `Arknights-DPS-Viewer-macos.zip` are written to `macos/build/viewer/`. Override this with `DPS_VIEWER_OUTPUT_DIR`. The build compiles only the viewer and shared damage model, signs the app locally, verifies its signature and runs offline import tests. Build output must not be committed.

```sh
"macos/build/viewer/Arknights DPS Viewer.app/Contents/MacOS/DPSViewer" --self-test
"macos/build/viewer/Arknights DPS Viewer.app/Contents/MacOS/DPSViewer" --inspect /absolute/path/capture.jsonl
```

Local validation on 2026-12-09: 28 offline assertions passed, covering cumulative snapshots, grouping, settlement corrections, a complete final line, chunk boundaries, malformed files, size limits, cancellation and FIFO rejection. Importing an existing 24-observation capture through the app's file picker displayed 摆渡人 damage 8529.65, average DPS 245.58 and battle time 34.73 seconds, matching independent file calculations. That capture has no ended frame.

The deployment target is macOS 13; the tested host is Apple Silicon running macOS 26.5. Older systems and other Macs are unverified. Windows source and Cargo configuration are unchanged; Windows build or live testing was not performed on this host.

Operator names are bundled; see [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt) for attribution and licensing. User captures are not bundled.
