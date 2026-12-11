import { invoke } from '@tauri-apps/api/core';
import type { Layout } from './overlayConfig';

/** Mirrors `Language` in `src-tauri/src/settings.rs`; `system` follows the system language. */
export type Language = 'system' | 'en' | 'zh-CN';

/** Mirrors `Settings` in `src-tauri/src/settings.rs`. */
export interface Settings {
  overlay: Record<string, unknown>;
  outputDir: string;
  language: Language;
  autoUpdateOperators: boolean;
  operatorsUrl: string;
}

/** Mirrors `OverlayStatus` in `src-tauri/src/main.rs`. */
export type OverlayStatus =
  | { state: 'stopped' }
  | { state: 'running'; editing: boolean }
  | { state: 'exited'; code: number | null; message: string | null };

/** Mirrors `Table` in `src-tauri/src/operators.rs`: the operator name table the overlay uses. */
export interface OperatorTable {
  origin: 'downloaded' | 'bundled';
  count: number;
  /** When its content last changed, in milliseconds since the Unix epoch. */
  modified: number;
}

/** Mirrors `Current` in `src-tauri/src/operators.rs`. */
export interface CurrentOperatorTable {
  /** The table the overlay gets; `null` when operators show their codenames. */
  table: OperatorTable | null;
  /** Tables passed over because they cannot be read or are not name tables. */
  skipped: { path: string; error: CommandError }[];
}

/** Mirrors `Saved` in `src-tauri/src/operators.rs`. */
export interface SavedOperators {
  changed: boolean;
  table: OperatorTable;
}

/** Mirrors `Error` in `src-tauri/src/error.rs`; commands reject with it. */
export type CommandError =
  | {
      kind:
        | 'configDir'
        | 'dataDir'
        | 'startOverlay'
        | 'stopOverlay'
        | 'overlayStatus'
        | 'overlayLanguage'
        | 'overlayConfig'
        | 'overlayEdit'
        | 'invalidOperators';
      detail: string;
    }
  | {
      kind: 'readSettings' | 'writeSettings' | 'readOperators' | 'writeOperators';
      path: string;
      detail: string;
    }
  | { kind: 'overlayMissing'; path: string }
  | { kind: 'gameEnvironment'; variable: string }
  | {
      kind:
        | 'relativeCaptureDir'
        | 'operatorsUrl'
        | 'alreadyRunning'
        | 'gameNotRunning'
        | 'multipleGames'
        | 'stopTimedOut'
        | 'noOperators';
    };

export const loadSettings = () => invoke<Settings>('load_settings');
/** `base`: the widget coordinates the form read; one the form did not change stays as saved. */
export const saveSettings = (settings: Settings, base: Layout) =>
  invoke<void>('save_settings', { settings, base });
/** Starts the overlay in `language`, the one the GUI shows. */
export const startOverlay = (language: Language) => invoke<void>('start_overlay', { language });
export const stopOverlay = () => invoke<void>('stop_overlay');
export const overlayStatus = () => invoke<OverlayStatus>('overlay_status');
/** Switches a running overlay to `language`, the one the GUI shows. */
export const setOverlayLanguage = (language: Language) =>
  invoke<void>('set_overlay_language', { language });
export const setOverlayEdit = (on: boolean) => invoke<void>('set_overlay_edit', { on });
/** The system's preferred UI languages, most preferred first. */
export const systemLanguages = () => invoke<string[]>('system_languages');
/** The table the overlay will use, and damaged ones it passes over. */
export const operatorTable = () => invoke<CurrentOperatorTable>('operator_table');
/** Saves downloaded data as the operator name table if it is one. */
export const saveOperators = (data: string) => invoke<SavedOperators>('save_operators', { data });
