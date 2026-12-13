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

// Keep the measurement with its rollback point. Display gaps can clear the line
// or remove recent rates without invalidating the last measured peak.
interface TickCheckpoint {
  dps: number | null;
  hps: number | null;
  operators: Record<string, OperatorPeak>;
  measured: Pick<LiveSnapshot, 'gameSeconds' | 'total' | 'totalHealing' | 'rows'>;
}

function sameCounters({ measured }: TickCheckpoint, next: LiveSnapshot) {
  if (
    measured.total !== next.total ||
    measured.totalHealing !== next.totalHealing ||
    measured.rows.length !== next.rows.length
  )
    return false;
  const previous = new Map(measured.rows.map((row) => [row.id, row]));
  return next.rows.every((row) => {
    const old = previous.get(row.id);
    return (
      old &&
      old.total === row.total &&
      old.healing === row.healing &&
      old.physical === row.physical &&
      old.arts === row.arts &&
      old.trueDamage === row.trueDamage &&
      old.elemental === row.elemental
    );
  });
}

function superseded(checkpoint: TickCheckpoint | null | undefined, next: LiveSnapshot) {
  return checkpoint &&
    next.groupState === 'ended' &&
    checkpoint.measured.gameSeconds === next.gameSeconds &&
    !sameCounters(checkpoint, next)
    ? checkpoint
    : null;
}

export interface LiveRoundRecord {
  beforeTick: TickCheckpoint | null;
  id: number;
  round: number;
  snapshot: LiveSnapshot;
  trend: LiveTrendPoint[];
  peakDps: number | null;
  peakHps: number | null;
  operatorPeaks: Record<string, OperatorPeak>;
}

const MAX_HISTORY_ROUNDS = 19;

// The launcher can reissue the frozen display with a newer revision while
// stopping or restarting. These messages contain no new counter observation.
function statusOnly(value: LiveSnapshot) {
  return ['paused', 'stopped', 'starting', 'error'].includes(value.phase);
}

function recentPoints(points: LiveTrendPoint[], value: LiveSnapshot) {
  const end = value.gameSeconds;
  return end === null ? points : points.filter((p) => p.seconds >= end - 60 && p.seconds <= end);
}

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
  let beforeTick: TickCheckpoint | null = null;
  let lastRevision = 0;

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
    // A measured correction can report an earlier endpoint than the carried
    // counters. Only the same producer's same round is eligible for replacement.
    const correction =
      next.groupState === 'ended' &&
      (prev.groupState === 'carriedForward' || prev.groupState === 'ended');
    const boundary = changedRound || (clockReset && !correction);
    if (boundary) saveRound(prev);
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
    const held = next.rows.length
      ? history.value.find(
          (entry) => entry.snapshot.sessionId === next.sessionId && entry.round === next.round,
        )
      : undefined;
    if (held) {
      if (statusOnly(next)) return;
      history.value = history.value.filter((entry) => entry !== held);
      // The archive can include an earlier same-poll settlement that already
      // invalidated the peak on the visible board.
      if (
        held.snapshot.estimated === next.estimated &&
        (prev.round === null || next.groupState === 'ended' || next.groupState === 'carriedForward')
      ) {
        peakDps.value = held.peakDps;
        peakHps.value = held.peakHps;
        operatorPeaks.value = held.operatorPeaks;
        beforeTick = held.beforeTick;
        if (next.groupState === 'ended' || next.groupState === 'carriedForward') {
          trend.value = held.trend;
        }
      }
    }
    const undo = superseded(beforeTick, next);
    if (undo) {
      if (trend.value.at(-1)?.seconds === next.gameSeconds) trend.value = trend.value.slice(0, -1);
      peakDps.value = undo.dps;
      peakHps.value = undo.hps;
      operatorPeaks.value = undo.operators;
      beforeTick = null;
    }
    if (next.phase !== 'live' || next.rows.length === 0) {
      if (trend.value.length) trend.value = recentPoints(trend.value, next);
      return;
    }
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
    }
    plottedSegment = next.rateSegment;
    const current = trend.value;
    const last = current.at(-1);
    const measured = {
      gameSeconds: seconds,
      total: next.total,
      totalHealing: next.totalHealing,
      rows: next.rows,
    };
    if (beforeTick?.measured.gameSeconds === seconds) {
      const unchanged = sameCounters(beforeTick, next);
      if (
        unchanged &&
        last?.seconds === seconds &&
        last.recentDps === next.recentDps &&
        last.recentHps === next.recentHps &&
        Object.keys(last.operators).length === next.rows.length &&
        next.rows.every((row) => {
          const old = last.operators[row.id];
          return old && old.dps === row.recentDps && old.hps === row.recentHps;
        })
      )
        return;
      if (!unchanged || last?.seconds === seconds) {
        peakDps.value = beforeTick.dps;
        peakHps.value = beforeTick.hps;
        operatorPeaks.value = beforeTick.operators;
      }
      beforeTick = { ...beforeTick, measured };
    } else {
      beforeTick = {
        dps: peakDps.value,
        hps: peakHps.value,
        operators: operatorPeaks.value,
        measured,
      };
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

  function saveRound(value: LiveSnapshot) {
    if (value.round === null || !value.rows.length) return;
    const entries = [...history.value];
    const index = entries.findIndex(
      (item) => item.snapshot.sessionId === value.sessionId && item.round === value.round,
    );
    const old = entries[index];
    // A poll can post several archive amendments before replacing the board.
    // That final switch must not overwrite an already amended record.
    if (
      old &&
      (old.snapshot.revision > value.revision || (!value.archiveOnly && statusOnly(value)))
    )
      return;
    const current = snapshot.value;
    const fromDisplay =
      !value.archiveOnly ||
      (current.sessionId === value.sessionId && current.round === value.round && !old);
    const source = fromDisplay
      ? {
          snapshot: value.archiveOnly ? current : value,
          trend: trend.value,
          peakDps: peakDps.value,
          peakHps: peakHps.value,
          operatorPeaks: operatorPeaks.value,
          beforeTick,
        }
      : old;
    const retained = source?.snapshot.estimated === value.estimated ? source : null;
    const undo = superseded(retained?.beforeTick, value);
    const item: LiveRoundRecord = {
      id: old?.id ?? ++archiveSeq,
      round: value.round,
      snapshot: {
        ...value,
        phase: value.phase === 'live' ? 'waitingBattle' : value.phase,
        groupState: value.groupState === 'active' ? 'lastObserved' : value.groupState,
        board: null,
        recentDps: null,
        recentHps: null,
        rows: value.rows.map((row) => ({ ...row, recentDps: null, recentHps: null })),
      },
      trend: recentPoints(
        (undo && retained?.trend.at(-1)?.seconds === value.gameSeconds
          ? retained.trend.slice(0, -1)
          : retained?.trend) ?? [],
        value,
      ),
      peakDps: undo ? undo.dps : (retained?.peakDps ?? null),
      peakHps: undo ? undo.hps : (retained?.peakHps ?? null),
      operatorPeaks: undo ? undo.operators : (retained?.operatorPeaks ?? {}),
      beforeTick: undo ? null : (retained?.beforeTick ?? null),
    };
    if (index >= 0) entries[index] = item;
    else entries.push(item);
    // The overlay can retire B before switching the visible board from A to C.
    // Both producers number rounds monotonically within a GUI session.
    entries.sort((a, b) => b.snapshot.sessionId - a.snapshot.sessionId || b.round - a.round);
    history.value = entries.slice(0, MAX_HISTORY_ROUNDS);
  }

  async function ensureSubscribed(): Promise<boolean> {
    if (!nativeStats.value) return false;
    if (channel) return true;
    const next = new Channel<LiveSnapshot>((value) => {
      if (value.revision > lastRevision || (value.revision === 0 && lastRevision === 0)) {
        lastRevision = value.revision;
        const previous = snapshot.value;
        if (value.archiveOnly) {
          saveRound(value);
          return;
        }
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
