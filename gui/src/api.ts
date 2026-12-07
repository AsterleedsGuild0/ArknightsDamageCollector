import { invoke } from '@tauri-apps/api/core';

/** Mirrors `Language` in `src-tauri/src/settings.rs`; `system` follows the system language. */
export type Language = 'system' | 'en' | 'zh-CN';

/** Mirrors `Settings` in `src-tauri/src/settings.rs`. */
export interface Settings {
  scale: number;
  anchorX: number;
  anchorY: number;
  outputDir: string;
  allowUac: boolean;
  language: Language;
}

/** Mirrors `OverlayStatus` in `src-tauri/src/main.rs`. */
export type OverlayStatus =
  | { state: 'stopped' }
  | { state: 'running' }
  | { state: 'exited'; code: number | null; message: string | null };

/** Mirrors `Error` in `src-tauri/src/error.rs`; commands reject with it. */
export type CommandError =
  | { kind: 'configDir' | 'startOverlay' | 'stopOverlay' | 'overlayStatus'; detail: string }
  | { kind: 'readSettings' | 'writeSettings'; path: string; detail: string }
  | { kind: 'overlayMissing'; path: string }
  | { kind: 'gameEnvironment'; variable: string }
  | {
      kind:
        | 'scaleRange'
        | 'anchorRange'
        | 'relativeCaptureDir'
        | 'alreadyRunning'
        | 'gameNotRunning'
        | 'multipleGames'
        | 'stopTimedOut';
    };

export const loadSettings = () => invoke<Settings>('load_settings');
export const saveSettings = (settings: Settings) => invoke<void>('save_settings', { settings });
/** Starts the overlay in `language`, the one the GUI shows. */
export const startOverlay = (language: Language) => invoke<void>('start_overlay', { language });
export const stopOverlay = () => invoke<void>('stop_overlay');
export const overlayStatus = () => invoke<OverlayStatus>('overlay_status');
