---
name: adc-package
description: Package Arknights Damage Collector for Windows x64, Linux x64 with Proton, or Apple Silicon macOS. Use for selecting a revision, reusing the native build cache, and verifying the distribution. Not for publication, installation, or live game acceptance.
---

# Package Arknights Damage Collector

## Select the source and host

- Confirm the repository, requested revision, checkout `HEAD`, and worktree status. For the latest remote branch, resolve its remote SHA and compare it to `HEAD`; a local branch name is not evidence that it is current. Never label a different or dirty tree as a clean build of that revision.
- Reuse an existing dedicated checkout for the platform; leave active worktrees untouched. The selected revision must contain the relevant platform entry point. The macOS app is on the macOS development branch until it lands on `main`; do not substitute a Windows or Proton build for it.

## Reuse caches

- Keep the same checkout path, Cargo target directory, Cargo home, Bun download cache, and `gui/node_modules` per platform. Do not share build output or `node_modules` between Windows, WSL/Linux, and macOS. Package names can change by revision without splitting their build caches.
- Let Cargo and Bun decide what changed from locked dependencies. Source changes, another `windows-sys` feature, and lockfile changes do not warrant clearing all caches. Vite still builds the frontend each time; identical output files keep their mtimes so they do not alone invalidate the Rust GUI.
- Use a new build directory for a toolchain/SDK change, suspected stale or corrupt artifacts, or an independent clean build. Preserve the old cache for comparison. Reuse trusted downloads when appropriate; keep machine paths and cached names tables in ignored local configuration.

## Run the repository entry point

Run from the checkout root. Check `bun --version` first. The committed `gui/bun.lock` requires Bun 1.4 or newer. If the selected Bun is older, put a compatible version first on `PATH` and keep the lockfile frozen. A relative `CARGO_TARGET_DIR` is resolved from the checkout root.

| Target | Entry point | Expected result |
| --- | --- | --- |
| Windows x64 MSVC | `pwsh -NoProfile -File scripts/dist-windows.ps1` | Portable ZIP with GUI, overlay, collector, names table, and checksums |
| Linux x86-64, including WSL2 Ubuntu for offline build verification | `bash scripts/dist-linux.sh [output-dir]` | Linux GUI plus Windows overlay, collector, and `libunwind.dll` for Proton, and the names table |
| Apple Silicon macOS with an existing verified runtime | `bash macos/build-tauri.sh` | Signed `.app` with the macOS native runtime and shared frontend |

Keep the checked-in relative Tauri `frontendDist` and use the platform script's production hook. On macOS keep `macos/build/tauri` in the same trusted checkout for bridge reuse. Both Tauri and AppKit require the verified client and existing resources (`existing-runtime.json` with its `Payload/DamageCollector`, optionally selected by `DPS_EXISTING_RESOURCES`). Never bypass reader preparation, signature verification or `--check-existing`, even on cache hits. Those checks are not permission to start the game or install anything.

## Verify and report

- Windows: require the script's executable, embedded asset and archive checks. Linux: identify the x86-64 ELF GUI, three x64 Windows PE files (including the DLL), and a valid names table in the final directory. WSL build checks are not live Proton acceptance.
- macOS: require the native packager's signature and bundled runtime check on Apple Silicon. For repeat builds, compare `time bash macos/build-tauri.sh` runs, the `MacOSRuntime` publication result and whether Cargo compiled `arknights-damage-gui`. The `[package]` Tauri build time includes preparation, frontend build and Cargo's `Finished` time; count it only once. If that host is unavailable, report what was checked and leave the native build and timing unverified.
- Report the source SHA, dirty status if applicable, artifact path and digest, elapsed time, and observed cache reuse. Do not launch the product, game, desktop or UAC, or publish a package as part of this workflow.
