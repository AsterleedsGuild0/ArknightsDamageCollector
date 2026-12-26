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

// The two palettes belong to a producer session, not to a wave or rate window.
// Indices are append-only, so history can share them without recoloring old lines.
export interface TrendColors {
  sessionId: number;
  dps: Map<string, number>;
  hps: Map<string, number>;
}

function newColors(sessionId: number): TrendColors {
  return { sessionId, dps: new Map(), hps: new Map() };
}

function assignColors(colors: TrendColors, { rows }: LiveSnapshot) {
  for (const rate of ['dps', 'hps'] as const) {
    const palette = colors[rate];
    let newcomers: string[] | undefined;
    for (const row of rows) {
      if ((rate === 'dps' ? row.total : (row.healing ?? 0)) > 0 && !palette.has(row.id)) {
        (newcomers ??= []).push(row.id);
      }
    }
    if (newcomers) {
      for (const id of newcomers.sort()) palette.set(id, palette.size);
    }
  }
  return colors;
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

// Changes of damage type or label do not change a DPS or HPS baseline.
function counterChanges({ measured }: TickCheckpoint, next: LiveSnapshot) {
  const rows = new Map(next.rows.map((row) => [row.id, row]));
  let rosterChanged = measured.rows.length !== rows.size;
  const operators = new Map<string, { dps: boolean; hps: boolean }>();
  for (const old of measured.rows) {
    const row = rows.get(old.id);
    if (!row) rosterChanged = true;
    const damage = !row || old.total !== row.total;
    const healing = !row || old.healing !== row.healing;
    if (damage || healing) operators.set(old.id, { dps: damage, hps: healing });
  }
  // With the same roster, corrections can redistribute counters without
  // changing the team's rate. The individual series still need rollback.
  const dps = rosterChanged || measured.total !== next.total;
  const hps = rosterChanged || measured.totalHealing !== next.totalHealing;
  return dps || hps || operators.size ? { dps, hps, operators } : null;
}

export interface LiveRoundRecord {
  beforeTick: TickCheckpoint | null;
  id: number;
  round: number;
  snapshot: LiveSnapshot;
  trend: LiveTrendPoint[];
  trendColors: TrendColors;
  peakDps: number | null;
  peakHps: number | null;
  operatorPeaks: Record<string, OperatorPeak>;
}

const MAX_HISTORY_ROUNDS = 19;
export const TREND_SECONDS = 300;

// The launcher can reissue the frozen display with a newer revision while
// stopping or restarting. A producer's error or starting notice, however,
// can accompany a new measurement from the same poll.
function statusOnly(value: LiveSnapshot) {
  return value.launcherTransition || value.phase === 'paused';
}

type Measurements = Pick<
  LiveRoundRecord,
  'trend' | 'peakDps' | 'peakHps' | 'operatorPeaks' | 'beforeTick'
>;

// An endpoint has no new rates of its own. Roll back only the series whose
// measured counters were replaced, both on screen and in archive-only delivery.
function correctedEndpoint(source: Measurements, next: LiveSnapshot) {
  const checkpoint = source.beforeTick;
  if (
    !checkpoint ||
    checkpoint.measured.gameSeconds !== next.gameSeconds ||
    (next.groupState !== 'ended' && next.groupState !== 'lastObserved') ||
    (statusOnly(next) && !next.archiveOnly)
  )
    return source;
  const changed = counterChanges(checkpoint, next);
  if (!changed) return source;

  const operatorPeaks = { ...source.operatorPeaks };
  const point = source.trend.at(-1);
  const matching = point?.seconds === next.gameSeconds ? point : null;
  const operators = { ...matching?.operators };
  for (const [id, metrics] of changed.operators) {
    const old = checkpoint.operators[id];
    const peak = operatorPeaks[id];
    const dps = (metrics.dps ? old : peak)?.dps ?? null;
    const hps = (metrics.hps ? old : peak)?.hps ?? null;
    if (dps === null && hps === null) delete operatorPeaks[id];
    else operatorPeaks[id] = { dps, hps };
    if (operators[id]) {
      operators[id] = {
        dps: metrics.dps ? null : operators[id].dps,
        hps: metrics.hps ? null : operators[id].hps,
      };
    }
  }
  let trend = source.trend;
  if (matching) {
    const recentDps = changed.dps ? null : matching.recentDps;
    const recentHps = changed.hps ? null : matching.recentHps;
    trend = trend.slice(0, -1);
    if (
      recentDps !== null ||
      recentHps !== null ||
      Object.values(operators).some((row) => row.dps !== null || row.hps !== null)
    ) {
      trend.push({ ...matching, recentDps, recentHps, operators });
    }
  }
  return {
    trend,
    operatorPeaks,
    beforeTick: checkpoint,
    peakDps: changed.dps ? checkpoint.dps : source.peakDps,
    peakHps: changed.hps ? checkpoint.hps : source.peakHps,
  };
}

function recentPoints(points: LiveTrendPoint[], value: LiveSnapshot) {
  const end = value.gameSeconds;
  return end === null
    ? points
    : points.filter((p) => p.seconds >= end - TREND_SECONDS && p.seconds <= end);
}

export const useLiveStore = defineStore('live', () => {
  const nativeStats = ref(false);
  const autoStart = ref(false);
  const platform = ref('windows');
  const isMacos = computed(() => platform.value === 'macos');
  const snapshot = shallowRef<LiveSnapshot>({
    sessionId: 0,
    launcherTransition: false,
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
  const trendColors = shallowRef(newColors(0));
  const peakDps = ref<number | null>(null);
  const peakHps = ref<number | null>(null);
  const operatorPeaks = shallowRef<Record<string, OperatorPeak>>({});
  const retainedRounds = shallowRef<LiveRoundRecord[]>([]);
  const history = computed(() => {
    const entries = retainedRounds.value;
    if (entries.length <= MAX_HISTORY_ROUNDS) return entries;
    // A paused board can already have a settlement. Keep all prior rounds
    // selectable until the board retires or the launcher stops the feed.
    return snapshot.value.launcherTransition
      ? entries.slice(0, MAX_HISTORY_ROUNDS)
      : entries.slice(1);
  });
  const failure = ref<unknown>(null);
  const busy = ref(false);
  const error = computed(() => (failure.value === null ? null : errorText(failure.value)));
  const label = computed(() => {
    const phase = snapshot.value.phase;
    if (phase === 'paused' && !isMacos.value) return i18n.global.t('live.displayPaused');
    if (phase === 'live' && isMacos.value) return i18n.global.t('live.phases.liveMac');
    return i18n.global.t(`live.phases.${phase}`);
  });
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

  function measurements(): Measurements {
    return {
      trend: trend.value,
      peakDps: peakDps.value,
      peakHps: peakHps.value,
      operatorPeaks: operatorPeaks.value,
      beforeTick,
    };
  }

  function colorsFor(value: LiveSnapshot) {
    // A whole wave can arrive as an archive before the first visible sample.
    const colors =
      trendColors.value.sessionId === value.sessionId
        ? trendColors.value
        : retainedRounds.value.find((item) => item.snapshot.sessionId === value.sessionId)
            ?.trendColors;
    return assignColors(colors ?? newColors(value.sessionId), value);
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
    if (boundary) {
      saveRound(prev);
      // A newer amendment can make saveRound skip the frozen board.
      if (retainedRounds.value.length > MAX_HISTORY_ROUNDS)
        retainedRounds.value = retainedRounds.value.slice(0, MAX_HISTORY_ROUNDS);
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
    const held = next.rows.length
      ? retainedRounds.value.find(
          (entry) => entry.snapshot.sessionId === next.sessionId && entry.round === next.round,
        )
      : undefined;
    if (held) {
      if (statusOnly(next)) return;
      retainedRounds.value = retainedRounds.value.filter((entry) => entry !== held);
      // The archive can include an earlier same-poll settlement that already
      // invalidated the peak on the visible board.
      const endpoint =
        next.groupState === 'ended' ||
        next.groupState === 'carriedForward' ||
        next.groupState === 'lastObserved';
      // A poll may finish on a later live sample, after archiving a correction
      // to the last displayed tick. Carry the rollback into that sample too.
      const amendedTick =
        held.snapshot.groupState === 'lastObserved' &&
        held.snapshot.gameSeconds === beforeTick?.measured.gameSeconds;
      if (
        held.snapshot.estimated === next.estimated &&
        (prev.round === null || endpoint || amendedTick)
      ) {
        peakDps.value = held.peakDps;
        peakHps.value = held.peakHps;
        operatorPeaks.value = held.operatorPeaks;
        beforeTick = held.beforeTick;
        if (endpoint || amendedTick) {
          trend.value = held.trend;
        }
      }
    }
    trendColors.value = held ? assignColors(held.trendColors, next) : colorsFor(next);
    if (next.phase !== 'live' || next.rows.length === 0) {
      const result = correctedEndpoint(measurements(), next);
      peakDps.value = result.peakDps;
      peakHps.value = result.peakHps;
      operatorPeaks.value = result.operatorPeaks;
      if (trend.value.length) trend.value = recentPoints(result.trend, next);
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
      ((!next.archiveOnly && prev.phase !== 'live') ||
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
      const unchanged = !counterChanges(beforeTick, next);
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
    // Keep the latest point in each half-second of game time. Peaks above
    // still use every tick, even those replaced before a bucket closes.
    const bucketEnd = Math.ceil(seconds * 2) / 2;
    let first = 0;
    while (first < current.length && current[first].seconds < seconds - TREND_SECONDS) first++;
    const updated = current.slice(first, last && last.seconds > bucketEnd - 0.5 ? -1 : undefined);
    updated.push({ seconds, recentDps: next.recentDps, recentHps: next.recentHps, operators });
    trend.value = updated;
  }

  function saveRound(value: LiveSnapshot) {
    if (value.round === null || !value.rows.length) return;
    const entries = [...retainedRounds.value];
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
          ...measurements(),
        }
      : old;
    const retained =
      source?.snapshot.estimated === value.estimated ? correctedEndpoint(source, value) : null;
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
      trend: recentPoints(retained?.trend ?? [], value),
      trendColors: colorsFor(value),
      peakDps: retained?.peakDps ?? null,
      peakHps: retained?.peakHps ?? null,
      operatorPeaks: retained?.operatorPeaks ?? {},
      beforeTick: retained?.beforeTick ?? null,
    };
    if (index >= 0) entries[index] = item;
    else entries.push(item);
    // The overlay can retire B before switching the visible board from A to C.
    // Both producers number rounds monotonically within a GUI session.
    entries.sort((a, b) => b.snapshot.sessionId - a.snapshot.sessionId || b.round - a.round);
    const newest = entries[0];
    const onDisplay =
      newest.snapshot.sessionId === current.sessionId && newest.round === current.round;
    retainedRounds.value = entries.slice(0, MAX_HISTORY_ROUNDS + (onDisplay ? 1 : 0));
  }

  async function ensureSubscribed(): Promise<boolean> {
    if (!nativeStats.value) return false;
    if (channel) return true;
    const next = new Channel<LiveSnapshot>((value) => {
      if (value.revision > lastRevision || (value.revision === 0 && lastRevision === 0)) {
        lastRevision = value.revision;
        const previous = snapshot.value;
        if (value.archiveOnly) {
          // A queued measurement follows its rate-free interrupted frame. Update the
          // same round's trend and rollback checkpoint without changing the display.
          if (
            value.phase === 'live' &&
            value.groupState === 'active' &&
            previous.groupState === 'lastObserved' &&
            !statusOnly(previous) &&
            previous.sessionId === value.sessionId &&
            previous.round === value.round &&
            previous.gameSeconds === value.gameSeconds
          ) {
            recordTrend(previous, value);
          } else {
            saveRound(value);
          }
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
    trendColors,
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
