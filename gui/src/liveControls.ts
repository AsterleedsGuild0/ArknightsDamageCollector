import { computed, ref, watch, type Ref } from 'vue';
import type { LivePhase, LiveRow } from './api';
import type { Messages } from './locales/en';
import type { OverlayConfig } from './overlayConfig';
import type { TrendColors } from './stores/live';

// Stopping terminates the process. Pausing only affects the display on Windows
// and Proton, and only a running macOS reader can resume after a connection error.
export function sessionAction(
  live: { nativeStats: boolean; isMacos: boolean; snapshot: { phase: LivePhase } },
  running: boolean,
) {
  if (!running)
    return { action: 'start', label: live.isMacos ? 'live.start' : 'live.startOverlay' } as const;
  if (!live.nativeStats) return null;
  if (live.snapshot.phase === 'paused' || (live.isMacos && live.snapshot.phase === 'error')) {
    return {
      action: 'resume',
      label: live.isMacos ? 'live.resume' : 'live.resumeDisplay',
    } as const;
  }
  return { action: 'pause', label: live.isMacos ? 'live.pause' : 'live.pauseDisplay' } as const;
}

type MetricTab = 'damage' | 'healing' | 'all';

export function operatorLines(
  slots: TrendColors,
  rows: LiveRow[],
  metric: MetricTab,
  curve: OverlayConfig['widgets']['curve'],
) {
  const lines = [];
  for (const row of rows) {
    for (const rate of ['dps', 'hps'] as const) {
      if (metric !== 'all' && (metric === 'healing') !== (rate === 'hps')) continue;
      if ((rate === 'dps' ? row.total : (row.healing ?? 0)) <= 0) continue;
      const index = slots[rate].get(row.id);
      if (index === undefined) continue;
      const slot = index * 2 + Number(rate === 'hps');
      // Same interleaved hue wheel as the native overlays (RGB channels 76..248).
      const palette = rate === 'dps' ? curve.palette : curve.hps.palette;
      const color = palette[index] ?? `hsl(${(slot * 137 + 210) % 360} 92.47% 63.53%)`;
      lines.push({ id: row.id, name: row.name, rate, color });
    }
  }
  return lines.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

export type DamageTypeKey = 'physical' | 'arts' | 'trueDamage' | 'elemental';
type DamageSortKey = 'total' | 'share' | 'averageDps' | 'recentDps' | DamageTypeKey;
type HealingSortKey = 'healing' | 'healingShare' | 'averageHps' | 'recentHps' | 'peakHps';
export type SortKey = DamageSortKey | HealingSortKey;

type HeaderText = `live.${keyof Messages['live']}`;
interface LiveColumn {
  key: SortKey;
  label: HeaderText;
  title?: HeaderText;
}

const metricColumns: Record<MetricTab, readonly LiveColumn[]> = {
  damage: [
    { key: 'total', label: 'live.total' },
    { key: 'share', label: 'live.share' },
    { key: 'averageDps', label: 'live.averageShort', title: 'live.average' },
    { key: 'recentDps', label: 'live.recentShort', title: 'live.recent' },
    { key: 'physical', label: 'live.physical' },
    { key: 'arts', label: 'live.arts' },
    { key: 'trueDamage', label: 'live.trueDamage' },
    { key: 'elemental', label: 'live.elemental' },
  ],
  healing: [
    { key: 'healing', label: 'live.healing' },
    { key: 'healingShare', label: 'live.share' },
    { key: 'averageHps', label: 'live.averageShort', title: 'live.averageHps' },
    { key: 'recentHps', label: 'live.recentShort', title: 'live.recentHps' },
    { key: 'peakHps', label: 'live.peak', title: 'live.peakHps' },
    { key: 'total', label: 'live.incidentalDamage' },
  ],
  all: [
    { key: 'total', label: 'live.total' },
    { key: 'share', label: 'live.damageShare' },
    { key: 'recentDps', label: 'live.dpsShort', title: 'live.recent' },
    { key: 'healing', label: 'live.healing' },
    { key: 'healingShare', label: 'live.healingShare' },
    { key: 'recentHps', label: 'live.hpsShort', title: 'live.recentHps' },
  ],
};

/**
 * Healing share for one table row: prefers the overlay's unified `healingShare` (which stays
 * consistent with displayed rows even under mixed instance/aggregate reconciliation while
 * preserving the authoritative aggregate `totalHealing`), falling back to `row.healing / total`
 * for macOS and legacy feeds that omit `healingShare`.
 */
export function rowHealingShare(row: LiveRow, totalHealing: number | null): number | null {
  if (row.healing === null) return null;
  if (typeof row.healingShare === 'number' && Number.isFinite(row.healingShare)) {
    return row.healingShare;
  }
  if (totalHealing === null) return null;
  return totalHealing > 0 ? row.healing / totalHealing : 0;
}

export function useLiveSorting() {
  const metric = ref<MetricTab>('damage');
  const columns = computed(() => metricColumns[metric.value]);
  const sortKey = ref<SortKey>('total');
  const sortDesc = ref(true);

  // A composition click changes tabs and then selects a more specific column.
  watch(
    metric,
    (next) => {
      sortKey.value = next === 'healing' ? 'healing' : 'total';
      sortDesc.value = true;
    },
    { flush: 'sync' },
  );

  function toggleSort(key: SortKey) {
    if (sortKey.value === key) {
      sortDesc.value = !sortDesc.value;
    } else {
      sortKey.value = key;
      sortDesc.value = true;
    }
  }

  function focusDamageType(key: DamageTypeKey) {
    metric.value = 'damage';
    if (sortKey.value === key && sortDesc.value) {
      sortKey.value = 'total';
    } else {
      sortKey.value = key;
      sortDesc.value = true;
    }
  }

  return { metric, columns, sortKey, sortDesc, toggleSort, focusDamageType };
}

// Keep transient state with this draft across component remounts. Reverting or
// loading a different draft must not carry over an unsaved duration.
const timedKeep = new WeakMap<OverlayConfig, number>();

export function useRetention(config: Readonly<Ref<OverlayConfig | undefined>>) {
  return computed({
    get: () => (config.value?.keepSeconds ?? 0) === 0,
    set(untilNext: boolean) {
      const current = config.value;
      if (!current) return;
      if (current.keepSeconds > 0) timedKeep.set(current, current.keepSeconds);
      current.keepSeconds = untilNext ? 0 : (timedKeep.get(current) ?? 30);
    },
  });
}
