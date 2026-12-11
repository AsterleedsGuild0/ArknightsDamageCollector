import { computed, ref, watch, type Ref } from 'vue';
import type { OverlayConfig } from './overlayConfig';

type MetricTab = 'damage' | 'healing' | 'all';
export type DamageTypeKey = 'physical' | 'arts' | 'trueDamage' | 'elemental';
type DamageSortKey = 'total' | 'share' | 'averageDps' | 'recentDps' | DamageTypeKey;
type HealingSortKey = 'healing' | 'healingShare' | 'averageHps' | 'recentHps' | 'peakHps';
export type SortKey = DamageSortKey | HealingSortKey;

export function useLiveSorting() {
  const metric = ref<MetricTab>('damage');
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

  return { metric, sortKey, sortDesc, toggleSort, focusDamageType };
}

export function useRetention(config: Readonly<Ref<OverlayConfig | undefined>>) {
  let lastTimedKeep = 30;
  return computed({
    get: () => (config.value?.keepSeconds ?? 0) === 0,
    set(untilNext: boolean) {
      const current = config.value;
      if (!current) return;
      if (current.keepSeconds > 0) lastTimedKeep = current.keepSeconds;
      current.keepSeconds = untilNext ? 0 : lastTimedKeep;
    },
  });
}
