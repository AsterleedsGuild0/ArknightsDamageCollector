import { invoke } from '@tauri-apps/api/core';
import type { Channel } from '@tauri-apps/api/core';
import type { Layout } from './overlayConfig';

/** Mirrors `Language` in `src-tauri/src/settings.rs`; `system` follows the system language. */
export type Language = 'system' | 'en' | 'zh-CN';

/** Mirrors `CollectorMode` in `src-tauri/src/settings.rs`. */
export type CollectorMode = 'auto' | 'readonly' | 'enhanced';

/** Actual active collector tier reported live by the overlay/launcher. */
export type CollectorKind = 'nativeHook' | 'wineHook' | 'hook' | 'readonly' | 'custom';

/** Mirrors `Settings` in `src-tauri/src/settings.rs`. */
export interface Settings {
  overlay: Record<string, unknown>;
  outputDir: string;
  collectorMode: CollectorMode;
  collectorPath: string;
  language: Language;
  autoUpdateOperators: boolean;
  operatorsUrl: string;
}

/** Mirrors `Exit` in `src-tauri/src/main.rs`: everything shown and copied about one exit. */
export interface OverlayExit {
  /** Which of this GUI's overlays exited; tells one exit from the next. */
  id: number;
  code: number | null;
  /** The overlay's last error line; `null` if it printed none. */
  message: string | null;
  /** The programs' version. */
  version: string;
  /** Host OS of the GUI (windows, linux with Proton, or macos). */
  os: string;
  /** Local path to the collector associated with the launched program. */
  collector: string;
  /** The program the overlay was started with; under Proton, the runner's `wine`. */
  program: string;
  args: string[];
}

/** Mirrors `OverlayStatus` in `src-tauri/src/main.rs`. */
export type OverlayStatus =
  | { state: 'stopped' }
  | { state: 'running'; editing: boolean; collectorKind: CollectorKind }
  | ({ state: 'exited' } & OverlayExit);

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
        | 'stopFailed'
        | 'overlayStatus'
        | 'overlayLanguage'
        | 'overlayConfig'
        | 'overlayEdit'
        | 'clipboard'
        | 'liveAction'
        | 'invalidOperators';
      detail: string;
    }
  | {
      kind: 'readSettings' | 'writeSettings' | 'readOperators' | 'writeOperators';
      path: string;
      detail: string;
    }
  | { kind: 'overlayMissing' | 'collectorMissing'; path: string }
  | { kind: 'gameEnvironment'; variable: string }
  | {
      kind:
        | 'overlayChanged'
        | 'relativeCaptureDir'
        | 'relativeCollectorPath'
        | 'operatorsUrl'
        | 'liveStopped'
        | 'alreadyRunning'
        | 'gameNotRunning'
        | 'multipleGames'
        | 'stopForced'
        | 'stopTimedOut'
        | 'noOperators'
        | 'operatorsTooLarge';
    };

export const loadSettings = () => invoke<Settings>('load_settings');
export interface LayoutNotice {
  sequence: number;
  layout: Layout;
}

export interface LayoutFailure extends LayoutNotice {
  error: CommandError;
}

export interface SavedForm extends LayoutNotice {
  settings: Settings;
  deliveryError: CommandError | null;
}

/** A receipt includes the actual on-disk layout, including any earlier drag. */
export const saveSettings = (
  settings: Settings,
  base: Layout,
  restore?: 'positions' | 'overlay',
  undo?: number,
) => invoke<SavedForm>('save_settings', { settings, base, restore, undo });
/** Starts the overlay in `language`, the one the GUI shows. */
export const startOverlay = (language: Language) => invoke<void>('start_overlay', { language });
export const stopOverlay = () => invoke<void>('stop_overlay');
/** Whether an enhanced/external collector file exists at `collectorPath` or next to the app. */
export const enhancedCollectorAvailable = (collectorPath: string) =>
  invoke<boolean>('enhanced_collector_available', { collectorPath });
/** Its state, and once it has exited, everything to troubleshoot that exit with. */
export const overlayStatus = () => invoke<OverlayStatus>('overlay_status');
/** Puts `text` on the system clipboard. */
export const copyText = (text: string) => invoke<void>('copy_text', { text });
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

export interface RuntimeCapabilities {
  nativeStats: boolean;
  autoStart: boolean;
  platform: string;
}

export type LivePhase =
  | 'starting'
  | 'waitingGame'
  | 'waitingBattle'
  | 'waitingDamage'
  | 'syncing'
  | 'live'
  | 'paused'
  | 'battlePaused'
  | 'spectating'
  | 'uncertain'
  | 'stalled'
  | 'delayed'
  | 'ended'
  | 'stopped'
  | 'error';

export interface LiveRow {
  id: string;
  name: string;
  cardUid?: number;
  total: number;
  averageDps: number | null;
  recentDps: number | null;
  healing: number | null;
  averageHps: number | null;
  recentHps: number | null;
  physical: number;
  arts: number;
  trueDamage: number;
  elemental: number;
  share: number;
  healingShare?: number | null;
}

export interface LiveSnapshot {
  /** Correct a retired group without displaying it again. */
  archiveOnly?: boolean;
  sessionId: number;
  /** The process reporting status, independent of the retained battle. */
  overlayId?: number;
  /** The launcher reissued the last board without observing new counters. */
  launcherTransition: boolean;
  phase: LivePhase;
  detail: string | null;
  diagnostic?: string | null;
  collectorKind?: CollectorKind | null;
  revision: number;
  observedAt: number | null;
  gameSeconds: number | null;
  round: number | null;
  /** Null on legacy feeds that do not establish player attribution. */
  estimated: boolean | null;
  rateSegment: number | null;
  groupState: 'active' | 'lastObserved' | 'ended' | 'carriedForward' | null;
  total: number | null;
  averageDps: number | null;
  recentDps: number | null;
  rows: LiveRow[];
  totalHealing: number | null;
  averageHps: number | null;
  recentHps: number | null;
  board: {
    level: string;
    width: number;
    height: number;
    units: {
      key: string;
      col: number;
      row: number;
      height: number;
      card_uid?: number;
      player_index?: number;
    }[];
  } | null;
}

export const runtimeCapabilities = () => invoke<RuntimeCapabilities>('runtime_capabilities');
export const subscribeLive = (onEvent: Channel<LiveSnapshot>) =>
  invoke<void>('subscribe_live', { onEvent });
export const liveAction = (action: 'pause' | 'resume' | 'showGame') =>
  invoke<void>('live_action', { action });
