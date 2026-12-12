import { Channel } from '@tauri-apps/api/core';
import { defineStore } from 'pinia';
import { computed, ref, shallowRef } from 'vue';
import { liveAction, runtimeCapabilities, subscribeLive, type LiveSnapshot } from '../api';
import { errorText, i18n } from '../i18n';
import { useOverlayStore } from './overlay';

export interface LiveTrendPoint {
  seconds: number;
  recentDps: number | null;
  recentHps: number | null;
  operators: Record<string, { dps: number | null; hps: number | null }>;
}

export interface OperatorPeak {
  dps: number | null;
  hps: number | null;
}

export interface LiveRoundRecord {
  id: number;
  round: number;
  snapshot: LiveSnapshot;
  trend: LiveTrendPoint[];
  peakDps: number | null;
  peakHps: number | null;
  operatorPeaks: Record<string, OperatorPeak>;
}

const MAX_HISTORY_ROUNDS = 19;

export const useLiveStore = defineStore('live', () => {
  const nativeStats = ref(false);
  const autoStart = ref(false);
  const platform = ref('windows');
  const isMacos = computed(() => platform.value === 'macos');
  const snapshot = shallowRef<LiveSnapshot>({
    sessionId: 0,
    phase: 'stopped',
    detail: null,
    revision: 0,
    observedAt: null,
    gameSeconds: null,
    round: null,
    groupState: null,
    estimated: null,
    rateSegment: null,
    total: null,
    averageDps: null,
    recentDps: null,
    totalHealing: null,
    averageHps: null,
    recentHps: null,
    rows: [],
    board: null,
  });
  const trend = shallowRef<LiveTrendPoint[]>([]);
  const peakDps = ref<number | null>(null);
  const peakHps = ref<number | null>(null);
  const operatorPeaks = shallowRef<Record<string, OperatorPeak>>({});
  const history = shallowRef<LiveRoundRecord[]>([]);
  const failure = ref<unknown>(null);
  const busy = ref(false);
  const error = computed(() => (failure.value === null ? null : errorText(failure.value)));
  const label = computed(() =>
    !isMacos.value && snapshot.value.phase === 'paused'
      ? i18n.global.t('live.displayPaused')
      : i18n.global.t(`live.phases.${snapshot.value.phase}`),
  );
  let channel: Channel<LiveSnapshot> | undefined;
  let archiveSeq = 0;
  // Compare with the last plotted frame even if several status updates arrived in between.
  let plottedSegment: number | null = null;
  // A correction may lower the most recent peak. Keep only the peak state
  // before that tick, including peaks older than the visible chart window.
  let beforeTick: {
    dps: number | null;
    hps: number | null;
    operators: Record<string, OperatorPeak>;
  } | null = null;

  async function load() {
    try {
      const capabilities = await runtimeCapabilities();
      nativeStats.value = capabilities.nativeStats;
      autoStart.value = capabilities.autoStart;
      platform.value = capabilities.platform;
    } catch {
      nativeStats.value = false;
      autoStart.value = false;
    }
  }

  function updatePeaks(next: LiveSnapshot) {
    if (next.recentDps !== null && Number.isFinite(next.recentDps)) {
      peakDps.value =
        peakDps.value === null ? next.recentDps : Math.max(peakDps.value, next.recentDps);
    }
    if (next.recentHps !== null && Number.isFinite(next.recentHps)) {
      peakHps.value =
        peakHps.value === null ? next.recentHps : Math.max(peakHps.value, next.recentHps);
    }
    let changed = false;
    const current = operatorPeaks.value;
    const updated: Record<string, OperatorPeak> = { ...current };
    for (const row of next.rows) {
      const existing = updated[row.id] ?? { dps: null, hps: null };
      let nextDps = existing.dps;
      let nextHps = existing.hps;
      if (row.recentDps !== null && Number.isFinite(row.recentDps)) {
        nextDps = nextDps === null ? row.recentDps : Math.max(nextDps, row.recentDps);
      }
      if (row.recentHps !== null && Number.isFinite(row.recentHps)) {
        nextHps = nextHps === null ? row.recentHps : Math.max(nextHps, row.recentHps);
      }
      if (nextDps !== existing.dps || nextHps !== existing.hps) {
        updated[row.id] = { dps: nextDps, hps: nextHps };
        changed = true;
      }
    }
    if (changed) operatorPeaks.value = updated;
  }

  function recordTrend(prev: LiveSnapshot, next: LiveSnapshot) {
    const changedRound = next.sessionId !== prev.sessionId || next.round !== prev.round;
    const clockReset =
      prev.gameSeconds !== null && next.gameSeconds !== null && next.gameSeconds < prev.gameSeconds;
    const boundary = changedRound || clockReset;
    if (boundary && prev.round !== null && prev.rows.length > 0) {
      const entry: LiveRoundRecord = {
        id: ++archiveSeq,
        round: prev.round,
        snapshot: prev.groupState === 'active' ? { ...prev, groupState: 'lastObserved' } : prev,
        trend: trend.value,
        peakDps: peakDps.value,
        peakHps: peakHps.value,
        operatorPeaks: operatorPeaks.value,
      };
      history.value = [entry, ...history.value].slice(0, MAX_HISTORY_ROUNDS);
    }
    const attributionChanged = next.estimated !== prev.estimated;
    if (boundary || next.rows.length === 0 || attributionChanged) {
      plottedSegment = null;
      trend.value = [];
      peakDps.value = null;
      peakHps.value = null;
      operatorPeaks.value = {};
      beforeTick = null;
    }
    // Retention can expire while spectating. A newer observation of the same
    // local round replaces its archived result, even if the first update is settlement.
    const held = history.value[0];
    if (
      prev.round === null &&
      next.rows.length > 0 &&
      held &&
      held.snapshot.sessionId === next.sessionId &&
      held.round === next.round
    ) {
      history.value = history.value.slice(1);
      if (held.snapshot.estimated === next.estimated) {
        peakDps.value = held.peakDps;
        peakHps.value = held.peakHps;
        operatorPeaks.value = held.operatorPeaks;
      }
    }
    if (next.phase !== 'live' || next.rows.length === 0) return;
    if (next.gameSeconds === null) {
      updatePeaks(next);
      return;
    }
    const seconds = next.gameSeconds;
    // A poll can deliver several new samples at once. Even when the last one has
    // rates again, never draw a line across the missing interval or a display pause.
    const lastPoint = trend.value.at(-1);
    if (
      lastPoint &&
      (prev.phase !== 'live' ||
        next.rateSegment !== plottedSegment ||
        seconds - lastPoint.seconds > 3)
    ) {
      trend.value = [];
      beforeTick = null;
    }
    plottedSegment = next.rateSegment;
    const current = trend.value;
    const last = current.at(-1);
    if (last?.seconds === seconds && beforeTick) {
      if (
        last.recentDps === next.recentDps &&
        last.recentHps === next.recentHps &&
        Object.keys(last.operators).length === next.rows.length &&
        next.rows.every((row) => {
          const old = last.operators[row.id];
          return old && old.dps === row.recentDps && old.hps === row.recentHps;
        })
      )
        return;
      peakDps.value = beforeTick.dps;
      peakHps.value = beforeTick.hps;
      operatorPeaks.value = beforeTick.operators;
    } else {
      beforeTick = { dps: peakDps.value, hps: peakHps.value, operators: operatorPeaks.value };
    }
    updatePeaks(next);
    const operators: Record<string, { dps: number | null; hps: number | null }> = {};
    for (const row of next.rows) {
      operators[row.id] = { dps: row.recentDps, hps: row.recentHps };
    }
    const updated = [
      ...current.filter((point) => point.seconds >= seconds - 60 && point.seconds < seconds),
      { seconds, recentDps: next.recentDps, recentHps: next.recentHps, operators },
    ];
    trend.value = updated.length > 130 ? updated.slice(updated.length - 130) : updated;
  }

  async function ensureSubscribed(): Promise<boolean> {
    if (!nativeStats.value) return false;
    if (channel) return true;
    const next = new Channel<LiveSnapshot>((value) => {
      if (
        value.revision > snapshot.value.revision ||
        (value.revision === 0 && snapshot.value.revision === 0)
      ) {
        const previous = snapshot.value;
        snapshot.value = value;
        recordTrend(previous, value);
      }
    });
    channel = next;
    try {
      await subscribeLive(next);
      return true;
    } catch (cause) {
      if (channel === next) channel = undefined;
      failure.value = cause;
      return false;
    }
  }

  async function connect() {
    if (!(await ensureSubscribed())) return;
    const overlay = useOverlayStore();
    await overlay.refresh();
    if (autoStart.value && !overlay.running && !overlay.busy) await overlay.start();
  }

  async function start() {
    failure.value = null;
    if (!(await ensureSubscribed())) return;
    const overlay = useOverlayStore();
    if (!overlay.running && !overlay.busy) await overlay.start();
  }

  async function action(value: 'pause' | 'resume' | 'showGame') {
    if (busy.value) return;
    busy.value = true;
    failure.value = null;
    try {
      await liveAction(value);
    } catch (cause) {
      failure.value = cause;
    } finally {
      busy.value = false;
    }
  }

  return {
    nativeStats,
    autoStart,
    platform,
    isMacos,
    snapshot,
    trend,
    peakDps,
    peakHps,
    operatorPeaks,
    history,
    error,
    label,
    busy,
    load,
    connect,
    start,
    action,
  };
});
