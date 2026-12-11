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

export const useLiveStore = defineStore('live', () => {
  const nativeStats = ref(false);
  const snapshot = shallowRef<LiveSnapshot>({
    phase: 'stopped',
    detail: null,
    revision: 0,
    observedAt: null,
    gameSeconds: null,
    round: null,
    groupState: null,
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
  const failure = ref<unknown>(null);
  const busy = ref(false);
  const error = computed(() => (failure.value === null ? null : errorText(failure.value)));
  const label = computed(() => i18n.global.t(`live.phases.${snapshot.value.phase}`));
  let channel: Channel<LiveSnapshot> | undefined;

  async function load() {
    try {
      nativeStats.value = (await runtimeCapabilities()).nativeStats;
    } catch {
      nativeStats.value = false;
    }
  }

  function recordTrend(prev: LiveSnapshot, next: LiveSnapshot) {
    const changedRound = next.round !== prev.round;
    const clockReset = (next.gameSeconds ?? 0) < (prev.gameSeconds ?? 0);
    if (changedRound || clockReset || next.rows.length === 0) {
      trend.value = [];
    }
    if (next.phase !== 'live' || next.gameSeconds === null) return;
    const seconds = next.gameSeconds;
    const current = trend.value;
    if (current.length > 0 && current[current.length - 1].seconds === seconds) return;
    const operators: Record<string, { dps: number | null; hps: number | null }> = {};
    for (const row of next.rows) {
      operators[row.id] = { dps: row.recentDps, hps: row.recentHps };
    }
    const updated = [
      ...current.filter((point) => point.seconds >= seconds - 60),
      { seconds, recentDps: next.recentDps, recentHps: next.recentHps, operators },
    ];
    trend.value = updated.length > 130 ? updated.slice(updated.length - 130) : updated;
  }

  async function ensureSubscribed(): Promise<boolean> {
    if (!nativeStats.value) return false;
    if (channel) return true;
    const next = new Channel<LiveSnapshot>((value) => {
      if (value.revision >= snapshot.value.revision) {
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
    if (!overlay.running && !overlay.busy) await overlay.start();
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

  return { nativeStats, snapshot, trend, error, label, busy, load, connect, start, action };
});
