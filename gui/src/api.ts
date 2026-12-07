import { invoke } from '@tauri-apps/api/core';

/** Mirrors `Settings` in `src-tauri/src/settings.rs`. */
export interface Settings {
  scale: number;
  anchorX: number;
  anchorY: number;
  outputDir: string;
  allowUac: boolean;
}

/** Mirrors `OverlayStatus` in `src-tauri/src/main.rs`. */
export type OverlayStatus =
  | { state: 'stopped' }
  | { state: 'running' }
  | { state: 'exited'; code: number | null; message: string | null };

export const loadSettings = () => invoke<Settings>('load_settings');
export const saveSettings = (settings: Settings) => invoke<void>('save_settings', { settings });
export const startOverlay = () => invoke<void>('start_overlay');
export const stopOverlay = () => invoke<void>('stop_overlay');
export const overlayStatus = () => invoke<OverlayStatus>('overlay_status');

/** Commands reject with the backend's error message. */
export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
