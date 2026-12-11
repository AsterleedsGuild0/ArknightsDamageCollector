<script setup lang="ts">
import {
  mdiArrowDown,
  mdiArrowUp,
  mdiClockOutline,
  mdiHeartPulse,
  mdiOpenInNew,
  mdiPause,
  mdiPlay,
  mdiSwordCross,
  mdiTune,
} from '@mdi/js';
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useTheme } from 'vuetify';
import type { LiveRow } from '../api';
import { useLiveStore, type LiveTrendPoint } from '../stores/live';
import { useOverlayStore } from '../stores/overlay';

type MetricTab = 'damage' | 'healing';
type DamageSortKey =
  | 'total'
  | 'share'
  | 'averageDps'
  | 'recentDps'
  | 'physical'
  | 'arts'
  | 'trueDamage'
  | 'elemental';
type HealingSortKey = 'healing' | 'share' | 'averageHps' | 'recentHps';
type SortKey = DamageSortKey | HealingSortKey;

interface SparklineGeometry {
  strokes: string[];
  areas: string[];
  dot: { x: number; y: number } | null;
}

const { t, locale } = useI18n();
const theme = useTheme();
const isDark = computed(() => theme.global.current.value.dark);
const live = useLiveStore();
const overlay = useOverlayStore();
const metric = ref<MetricTab>('damage');
const activeOnly = ref(false);
const sortKey = ref<SortKey>('total');
const sortDesc = ref(true);

watch(metric, (next) => {
  sortKey.value = next === 'damage' ? 'total' : 'healing';
  sortDesc.value = true;
});

function toggleSort(key: SortKey) {
  if (sortKey.value === key) {
    sortDesc.value = !sortDesc.value;
  } else {
    sortKey.value = key;
    sortDesc.value = true;
  }
}

const resume = computed(() => ['paused', 'error'].includes(live.snapshot.phase));

const intFormat = computed(() => new Intl.NumberFormat(locale.value, { maximumFractionDigits: 0 }));
const oneDecimalFormat = computed(
  () =>
    new Intl.NumberFormat(locale.value, {
      minimumFractionDigits: 1,
      maximumFractionDigits: 1,
    }),
);
const exactFormat = computed(
  () =>
    new Intl.NumberFormat(locale.value, {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    }),
);
const timeFormat = computed(
  () =>
    new Intl.DateTimeFormat(locale.value, {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
      hour12: false,
    }),
);

/** Readable value: grouped integer for >= 100, 1 decimal for small positives, 0 for zero, — for null. */
function formatAmount(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—';
  if (value === 0) return '0';
  return Math.abs(value) >= 100
    ? intFormat.value.format(value)
    : oneDecimalFormat.value.format(value);
}

function formatRate(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—';
  return `${formatAmount(value)}/s`;
}

function formatExact(value: number | null | undefined, suffix = ''): string | undefined {
  if (value === null || value === undefined || !Number.isFinite(value)) return undefined;
  return `${exactFormat.value.format(value)}${suffix}`;
}

function formatShare(ratio: number | null): string {
  if (ratio === null || !Number.isFinite(ratio)) return '—';
  return `${oneDecimalFormat.value.format(ratio * 100)}%`;
}

function formatExactShare(ratio: number | null): string | undefined {
  if (ratio === null || !Number.isFinite(ratio)) return undefined;
  return `${exactFormat.value.format(ratio * 100)}%`;
}

function healingShare(row: LiveRow): number | null {
  const total = live.snapshot.totalHealing;
  if (row.healing === null || total === null) return null;
  return total > 0 ? row.healing / total : 0;
}

const secondsLabel = computed(() =>
  live.snapshot.gameSeconds === null
    ? '—'
    : t('live.secondsValue', { seconds: oneDecimalFormat.value.format(live.snapshot.gameSeconds) }),
);

const secondsExactTitle = computed(() =>
  live.snapshot.gameSeconds === null
    ? undefined
    : t('live.secondsValue', { seconds: exactFormat.value.format(live.snapshot.gameSeconds) }),
);

const observed = computed(() =>
  live.snapshot.observedAt === null ? '—' : timeFormat.value.format(live.snapshot.observedAt),
);

const damageActiveCount = computed(() => live.snapshot.rows.filter((row) => row.total > 0).length);
const healingActiveCount = computed(
  () => live.snapshot.rows.filter((row) => (row.healing ?? 0) > 0).length,
);

/** Team damage composition by type for the stacked bar and legend. */
const composition = computed(() => {
  const sums = { physical: 0, arts: 0, trueDamage: 0, elemental: 0 };
  for (const row of live.snapshot.rows) {
    sums.physical += row.physical;
    sums.arts += row.arts;
    sums.trueDamage += row.trueDamage;
    sums.elemental += row.elemental;
  }
  const total = sums.physical + sums.arts + sums.trueDamage + sums.elemental;
  if (total <= 0) return [];
  return (
    [
      { key: 'physical', label: t('live.physical'), value: sums.physical, cls: 'type-physical' },
      { key: 'arts', label: t('live.arts'), value: sums.arts, cls: 'type-arts' },
      { key: 'trueDamage', label: t('live.trueDamage'), value: sums.trueDamage, cls: 'type-true' },
      {
        key: 'elemental',
        label: t('live.elemental'),
        value: sums.elemental,
        cls: 'type-elemental',
      },
    ] as const
  )
    .filter((item) => item.value > 0)
    .map((item) => ({ ...item, percent: (item.value / total) * 100 }));
});

const healerClasses = ['heal-tier-1', 'heal-tier-2', 'heal-tier-3', 'heal-tier-4'] as const;

/** Top healers breakdown for the symmetric healing distribution bar and legend. */
const healingComposition = computed(() => {
  const total = live.snapshot.totalHealing;
  if (total === null || total <= 0) return [];
  const healers = live.snapshot.rows
    .filter((row) => (row.healing ?? 0) > 0)
    .sort((a, b) => (b.healing ?? 0) - (a.healing ?? 0) || a.id.localeCompare(b.id));
  if (healers.length === 0) return [];
  const top = healers.slice(0, 3).map((row, index) => ({
    key: row.id,
    label: row.name,
    value: row.healing ?? 0,
    percent: ((row.healing ?? 0) / total) * 100,
    cls: healerClasses[index],
  }));
  const remainder = healers.slice(3).reduce((sum, row) => sum + (row.healing ?? 0), 0);
  if (remainder > 0) {
    top.push({
      key: '__other__',
      label: `+${healers.length - 3}`,
      value: remainder,
      percent: (remainder / total) * 100,
      cls: healerClasses[3],
    });
  }
  return top;
});

function buildSparkline(
  points: LiveTrendPoint[],
  pick: (point: LiveTrendPoint) => number | null,
): SparklineGeometry {
  const width = 104;
  const height = 28;
  const padY = 3;
  const usableHeight = height - padY * 2;
  const validValues = points
    .map(pick)
    .filter((value): value is number => value !== null && Number.isFinite(value));
  if (validValues.length < 2) return { strokes: [], areas: [], dot: null };
  const start = points[0].seconds;
  const span = Math.max(1, points[points.length - 1].seconds - start);
  const ceiling = Math.max(...validValues, 1);

  const segments: { x: number; y: number }[][] = [];
  let current: { x: number; y: number }[] = [];
  for (const point of points) {
    const val = pick(point);
    if (val !== null && Number.isFinite(val)) {
      const x = ((point.seconds - start) / span) * width;
      const y = height - padY - (Math.max(0, val) / ceiling) * usableHeight;
      current.push({ x: Number(x.toFixed(1)), y: Number(y.toFixed(1)) });
    } else if (current.length > 0) {
      segments.push(current);
      current = [];
    }
  }
  if (current.length > 0) segments.push(current);

  const strokes: string[] = [];
  const areas: string[] = [];
  let dot: { x: number; y: number } | null = null;
  for (const seg of segments) {
    if (seg.length >= 2) {
      const d = seg.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x} ${pt.y}`).join(' ');
      strokes.push(d);
      const first = seg[0];
      const last = seg[seg.length - 1];
      areas.push(`${d} L${last.x} ${height} L${first.x} ${height} Z`);
    }
    if (seg.length > 0) dot = seg[seg.length - 1];
  }
  return { strokes, areas, dot };
}

const dpsSparkline = computed(() => buildSparkline(live.trend, (point) => point.recentDps));
const hpsSparkline = computed(() => buildSparkline(live.trend, (point) => point.recentHps));

function sortValue(row: LiveRow, key: SortKey): number | null {
  if (key === 'share') return metric.value === 'damage' ? row.share : healingShare(row);
  return row[key];
}

const rows = computed(() => {
  const source = activeOnly.value
    ? live.snapshot.rows.filter((row) =>
        metric.value === 'damage' ? row.total > 0 : (row.healing ?? 0) > 0,
      )
    : live.snapshot.rows;
  const key = sortKey.value;
  const dir = sortDesc.value ? -1 : 1;
  return [...source].sort((a, b) => {
    const left = sortValue(a, key);
    const right = sortValue(b, key);
    // Keep missing values at the bottom regardless of sort direction.
    if (left === null && right === null) return a.id.localeCompare(b.id);
    if (left === null) return 1;
    if (right === null) return -1;
    if (left !== right) return (left - right) * dir;
    return a.id.localeCompare(b.id);
  });
});

const displayRows = computed(() =>
  rows.value.map((row) => ({
    row,
    share: metric.value === 'damage' ? row.share : healingShare(row),
  })),
);

function rankBadgeClass(row: LiveRow, index: number): string {
  if (!sortDesc.value || index >= 3) return '';
  const value = sortValue(row, sortKey.value);
  return value !== null && value > 0 ? `rank-badge--top-${index + 1}` : '';
}

const maxMetric = computed(() => {
  let peak = 0;
  for (const row of rows.value) {
    const val = metric.value === 'damage' ? row.total : (row.healing ?? 0);
    if (val > peak) peak = val;
  }
  return peak;
});

function damageSegments(row: LiveRow) {
  if (maxMetric.value <= 0 || row.total <= 0) return [];
  const scale = (row.total / maxMetric.value) * 100;
  return [
    { key: 'physical', cls: 'type-physical', width: (row.physical / row.total) * scale },
    { key: 'arts', cls: 'type-arts', width: (row.arts / row.total) * scale },
    { key: 'trueDamage', cls: 'type-true', width: (row.trueDamage / row.total) * scale },
    { key: 'elemental', cls: 'type-elemental', width: (row.elemental / row.total) * scale },
  ].filter((seg) => seg.width > 0);
}

function healingBarWidth(row: LiveRow): number {
  if (maxMetric.value <= 0 || !row.healing || row.healing <= 0) return 0;
  return (row.healing / maxMetric.value) * 100;
}

const errorBanner = computed(() => {
  if (live.error) return live.error;
  if (overlay.error) return overlay.error;
  const exitMessage = overlay.exit?.message;
  if (exitMessage && exitMessage !== live.snapshot.detail) return exitMessage;
  return null;
});
</script>

<template>
  <div class="live-page" :class="{ 'live-page--dark': isDark }">
    <v-card class="mb-3">
      <v-card-text class="py-3 px-4">
        <div class="command-bar mb-3">
          <div class="d-flex align-center flex-wrap ga-2">
            <v-chip v-if="live.snapshot.round !== null" size="small" variant="outlined">
              {{ t('live.group', { number: live.snapshot.round })
              }}<template v-if="live.snapshot.groupState">
                · {{ t(`live.groups.${live.snapshot.groupState}`) }}</template
              >
            </v-chip>
            <v-chip
              size="small"
              variant="tonal"
              :prepend-icon="mdiClockOutline"
              :title="secondsExactTitle"
              class="tabular"
            >
              {{ secondsLabel }}
            </v-chip>
            <span class="text-caption text-medium-emphasis tabular">
              {{ t('live.updated', { time: observed }) }}
            </span>
          </div>

          <div class="d-flex align-center flex-wrap ga-2">
            <v-btn
              v-if="!overlay.running"
              size="small"
              :prepend-icon="mdiPlay"
              variant="flat"
              color="primary"
              :disabled="overlay.busy"
              :loading="overlay.busy"
              @click="live.start"
              >{{ t('live.start') }}</v-btn
            >
            <v-btn
              v-else
              size="small"
              :prepend-icon="resume ? mdiPlay : mdiPause"
              variant="flat"
              color="primary"
              :loading="live.busy"
              @click="live.action(resume ? 'resume' : 'pause')"
            >
              {{ t(resume ? 'live.resume' : 'live.pause') }}
            </v-btn>
            <v-btn
              size="small"
              :prepend-icon="mdiOpenInNew"
              variant="tonal"
              :disabled="!overlay.running || live.busy"
              @click="live.action('showGame')"
              >{{ t('live.showGame') }}</v-btn
            >
            <v-btn
              size="small"
              :prepend-icon="mdiTune"
              :variant="overlay.editing ? 'flat' : 'tonal'"
              :color="overlay.editing ? 'success' : undefined"
              :disabled="!overlay.running || overlay.busy || overlay.changingEdit"
              :loading="overlay.changingEdit"
              @click="overlay.setEdit(!overlay.editing)"
              >{{ t('live.editOverlay') }}</v-btn
            >
          </div>
        </div>

        <div class="summary-grid">
          <div class="summary-panel summary-panel--damage">
            <div class="d-flex align-center justify-space-between mb-1">
              <span class="summary-heading">
                <v-icon :icon="mdiSwordCross" size="15" class="mr-1" />
                {{ t('live.damageSummary') }}
              </span>
              <span v-if="damageActiveCount > 0" class="text-caption text-medium-emphasis tabular">
                {{ t('live.operatorsCount', { count: damageActiveCount }) }}
              </span>
            </div>

            <div class="hero-row">
              <div
                class="hero-value tabular"
                :class="{ 'text-medium-emphasis': live.snapshot.total === null }"
                :title="formatExact(live.snapshot.total)"
              >
                {{ formatAmount(live.snapshot.total) }}
              </div>
              <svg
                v-if="dpsSparkline.strokes.length > 0"
                class="sparkline sparkline--damage"
                viewBox="0 0 104 28"
                preserveAspectRatio="none"
                aria-hidden="true"
              >
                <path
                  v-for="(area, idx) in dpsSparkline.areas"
                  :key="`da-${idx}`"
                  :d="area"
                  class="sparkline-area"
                />
                <path
                  v-for="(stroke, idx) in dpsSparkline.strokes"
                  :key="`ds-${idx}`"
                  :d="stroke"
                  class="sparkline-stroke"
                />
                <circle
                  v-if="dpsSparkline.dot"
                  :cx="dpsSparkline.dot.x"
                  :cy="dpsSparkline.dot.y"
                  r="2.2"
                  class="sparkline-dot"
                />
              </svg>
            </div>

            <div class="sub-metrics mt-2">
              <div class="sub-metric">
                <span class="sub-label">{{ t('live.average') }}</span>
                <span
                  class="sub-value tabular"
                  :class="{ 'text-medium-emphasis': live.snapshot.averageDps === null }"
                  :title="formatExact(live.snapshot.averageDps, '/s')"
                >
                  {{ formatRate(live.snapshot.averageDps) }}
                </span>
              </div>
              <div class="sub-metric">
                <span class="sub-label">{{ t('live.recent') }}</span>
                <span
                  class="sub-value tabular"
                  :class="{ 'text-medium-emphasis': live.snapshot.recentDps === null }"
                  :title="formatExact(live.snapshot.recentDps, '/s')"
                >
                  {{ formatRate(live.snapshot.recentDps) }}
                </span>
              </div>
            </div>

            <div v-if="composition.length > 0" class="mt-2">
              <div class="composition-bar">
                <span
                  v-for="item in composition"
                  :key="item.key"
                  :class="['composition-segment', item.cls]"
                  :style="{ width: `${item.percent}%` }"
                  :title="`${item.label}: ${formatExact(item.value)} (${oneDecimalFormat.format(item.percent)}%)`"
                />
              </div>
              <div class="composition-legend mt-1">
                <span v-for="item in composition" :key="item.key" class="legend-item tabular">
                  <span :class="['legend-dot', item.cls]" />
                  {{ item.label }} {{ oneDecimalFormat.format(item.percent) }}%
                </span>
              </div>
            </div>
          </div>

          <div class="summary-panel summary-panel--healing">
            <div class="d-flex align-center justify-space-between mb-1">
              <span class="summary-heading summary-heading--healing">
                <v-icon :icon="mdiHeartPulse" size="15" class="mr-1" />
                {{ t('live.healingSummary') }}
              </span>
              <span v-if="healingActiveCount > 0" class="text-caption text-medium-emphasis tabular">
                {{ t('live.operatorsCount', { count: healingActiveCount }) }}
              </span>
            </div>

            <div class="hero-row">
              <div
                class="hero-value tabular"
                :class="{ 'text-medium-emphasis': live.snapshot.totalHealing === null }"
                :title="formatExact(live.snapshot.totalHealing)"
              >
                {{ formatAmount(live.snapshot.totalHealing) }}
              </div>
              <svg
                v-if="hpsSparkline.strokes.length > 0"
                class="sparkline sparkline--healing"
                viewBox="0 0 104 28"
                preserveAspectRatio="none"
                aria-hidden="true"
              >
                <path
                  v-for="(area, idx) in hpsSparkline.areas"
                  :key="`ha-${idx}`"
                  :d="area"
                  class="sparkline-area"
                />
                <path
                  v-for="(stroke, idx) in hpsSparkline.strokes"
                  :key="`hs-${idx}`"
                  :d="stroke"
                  class="sparkline-stroke"
                />
                <circle
                  v-if="hpsSparkline.dot"
                  :cx="hpsSparkline.dot.x"
                  :cy="hpsSparkline.dot.y"
                  r="2.2"
                  class="sparkline-dot"
                />
              </svg>
            </div>

            <div class="sub-metrics mt-2">
              <div class="sub-metric">
                <span class="sub-label">{{ t('live.averageHps') }}</span>
                <span
                  class="sub-value tabular"
                  :class="{ 'text-medium-emphasis': live.snapshot.averageHps === null }"
                  :title="formatExact(live.snapshot.averageHps, '/s')"
                >
                  {{ formatRate(live.snapshot.averageHps) }}
                </span>
              </div>
              <div class="sub-metric">
                <span class="sub-label">{{ t('live.recentHps') }}</span>
                <span
                  class="sub-value tabular"
                  :class="{ 'text-medium-emphasis': live.snapshot.recentHps === null }"
                  :title="formatExact(live.snapshot.recentHps, '/s')"
                >
                  {{ formatRate(live.snapshot.recentHps) }}
                </span>
              </div>
            </div>

            <div v-if="healingComposition.length > 0" class="mt-2">
              <div class="composition-bar">
                <span
                  v-for="item in healingComposition"
                  :key="item.key"
                  :class="['composition-segment', item.cls]"
                  :style="{ width: `${item.percent}%` }"
                  :title="`${item.label}: ${formatExact(item.value)} (${oneDecimalFormat.format(item.percent)}%)`"
                />
              </div>
              <div class="composition-legend mt-1">
                <span
                  v-for="item in healingComposition"
                  :key="item.key"
                  class="legend-item tabular"
                >
                  <span :class="['legend-dot', item.cls]" />
                  <span class="legend-name">{{ item.label }}</span>
                  {{ oneDecimalFormat.format(item.percent) }}%
                </span>
              </div>
            </div>
          </div>
        </div>

        <v-alert
          v-if="live.snapshot.detail"
          :type="live.snapshot.phase === 'error' ? 'error' : 'warning'"
          variant="tonal"
          density="compact"
          class="mt-3"
          >{{ live.snapshot.detail }}</v-alert
        >
        <v-alert v-if="errorBanner" type="error" variant="tonal" density="compact" class="mt-3">
          {{ errorBanner }}
        </v-alert>
      </v-card-text>
    </v-card>

    <v-card>
      <div class="d-flex align-center justify-space-between flex-wrap pr-3">
        <v-tabs v-model="metric" density="compact">
          <v-tab value="damage">
            {{ t('live.damageTab') }}
            <v-chip
              v-if="damageActiveCount > 0"
              size="x-small"
              class="ms-2 tabular"
              variant="tonal"
            >
              {{ damageActiveCount }}
            </v-chip>
          </v-tab>
          <v-tab value="healing">
            {{ t('live.healingTab') }}
            <v-chip
              v-if="healingActiveCount > 0"
              size="x-small"
              class="ms-2 tabular"
              variant="tonal"
            >
              {{ healingActiveCount }}
            </v-chip>
          </v-tab>
        </v-tabs>
        <v-switch
          v-model="activeOnly"
          :label="t('live.activeOnly')"
          density="compact"
          color="primary"
          hide-details
          class="my-0 ms-3"
        />
      </div>
      <v-divider />
      <v-alert
        v-if="
          metric === 'healing' &&
          live.snapshot.rows.length > 0 &&
          live.snapshot.totalHealing === null
        "
        type="info"
        variant="tonal"
        density="compact"
        class="ma-3"
        >{{ t('live.healingUnavailable') }}</v-alert
      >
      <v-table hover density="compact" class="live-table">
        <thead>
          <tr>
            <th class="rank-col sticky-rank">#</th>
            <th class="operator-col sticky-operator">{{ t('live.operator') }}</th>
            <th class="sortable" @click="toggleSort(metric === 'damage' ? 'total' : 'healing')">
              <span>{{ t(metric === 'damage' ? 'live.total' : 'live.healing') }}</span>
              <v-icon
                v-if="sortKey === (metric === 'damage' ? 'total' : 'healing')"
                :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                size="13"
                class="ms-1"
              />
            </th>
            <th class="sortable" @click="toggleSort('share')">
              <span>{{ t('live.share') }}</span>
              <v-icon
                v-if="sortKey === 'share'"
                :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                size="13"
                class="ms-1"
              />
            </th>
            <th
              class="sortable"
              :title="t(metric === 'damage' ? 'live.average' : 'live.averageHps')"
              @click="toggleSort(metric === 'damage' ? 'averageDps' : 'averageHps')"
            >
              <span>{{ t('live.averageShort') }}</span>
              <v-icon
                v-if="sortKey === (metric === 'damage' ? 'averageDps' : 'averageHps')"
                :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                size="13"
                class="ms-1"
              />
            </th>
            <th
              class="sortable"
              :title="t(metric === 'damage' ? 'live.recent' : 'live.recentHps')"
              @click="toggleSort(metric === 'damage' ? 'recentDps' : 'recentHps')"
            >
              <span>{{ t('live.recentShort') }}</span>
              <v-icon
                v-if="sortKey === (metric === 'damage' ? 'recentDps' : 'recentHps')"
                :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                size="13"
                class="ms-1"
              />
            </th>
            <template v-if="metric === 'damage'">
              <th class="sortable" @click="toggleSort('physical')">
                <span>{{ t('live.physical') }}</span>
                <v-icon
                  v-if="sortKey === 'physical'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th class="sortable" @click="toggleSort('arts')">
                <span>{{ t('live.arts') }}</span>
                <v-icon
                  v-if="sortKey === 'arts'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th class="sortable" @click="toggleSort('trueDamage')">
                <span>{{ t('live.trueDamage') }}</span>
                <v-icon
                  v-if="sortKey === 'trueDamage'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th class="sortable" @click="toggleSort('elemental')">
                <span>{{ t('live.elemental') }}</span>
                <v-icon
                  v-if="sortKey === 'elemental'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
            </template>
          </tr>
        </thead>
        <tbody>
          <tr v-for="({ row, share }, index) in displayRows" :key="row.id">
            <td class="rank-col sticky-rank">
              <span :class="['rank-badge', rankBadgeClass(row, index)]">
                {{ index + 1 }}
              </span>
            </td>
            <td class="operator-col sticky-operator" :title="row.id">
              <div class="operator-name">{{ row.name }}</div>
              <div class="row-bar">
                <template v-if="metric === 'damage'">
                  <span
                    v-for="seg in damageSegments(row)"
                    :key="seg.key"
                    :class="['row-bar-segment', seg.cls]"
                    :style="{ width: `${seg.width}%` }"
                  />
                </template>
                <span
                  v-else-if="healingBarWidth(row) > 0"
                  class="row-bar-segment type-healing"
                  :style="{ width: `${healingBarWidth(row)}%` }"
                />
              </div>
            </td>
            <td
              class="primary-cell"
              :class="{
                'cell-muted':
                  metric === 'damage' ? row.total === 0 : !row.healing || row.healing === 0,
              }"
              :title="formatExact(metric === 'damage' ? row.total : row.healing)"
            >
              {{ formatAmount(metric === 'damage' ? row.total : row.healing) }}
            </td>
            <td :class="{ 'cell-muted': !share }" :title="formatExactShare(share)">
              {{ formatShare(share) }}
            </td>
            <td
              :class="{
                'cell-muted': metric === 'damage' ? !row.averageDps : !row.averageHps,
              }"
              :title="formatExact(metric === 'damage' ? row.averageDps : row.averageHps, '/s')"
            >
              {{ formatRate(metric === 'damage' ? row.averageDps : row.averageHps) }}
            </td>
            <td
              :class="{
                'cell-muted': metric === 'damage' ? !row.recentDps : !row.recentHps,
              }"
              :title="formatExact(metric === 'damage' ? row.recentDps : row.recentHps, '/s')"
            >
              {{ formatRate(metric === 'damage' ? row.recentDps : row.recentHps) }}
            </td>
            <template v-if="metric === 'damage'">
              <td
                :class="row.physical > 0 ? 'text-physical' : 'cell-muted'"
                :title="formatExact(row.physical)"
              >
                {{ formatAmount(row.physical) }}
              </td>
              <td :class="row.arts > 0 ? 'text-arts' : 'cell-muted'" :title="formatExact(row.arts)">
                {{ formatAmount(row.arts) }}
              </td>
              <td
                :class="row.trueDamage > 0 ? 'text-true' : 'cell-muted'"
                :title="formatExact(row.trueDamage)"
              >
                {{ formatAmount(row.trueDamage) }}
              </td>
              <td
                :class="row.elemental > 0 ? 'text-elemental' : 'cell-muted'"
                :title="formatExact(row.elemental)"
              >
                {{ formatAmount(row.elemental) }}
              </td>
            </template>
          </tr>
          <tr v-if="rows.length === 0">
            <td
              :colspan="metric === 'damage' ? 10 : 6"
              class="text-center text-medium-emphasis py-8"
            >
              {{ live.snapshot.rows.length === 0 ? t('live.empty') : t('live.emptyFiltered') }}
            </td>
          </tr>
        </tbody>
      </v-table>
      <v-divider />
      <v-card-text class="py-2 px-4 text-caption text-medium-emphasis">{{
        t('live.note')
      }}</v-card-text>
    </v-card>
  </div>
</template>

<style scoped>
.live-page {
  --color-physical: #e65100;
  --color-arts: #0277bd;
  --color-true: #7b1fa2;
  --color-elemental: #c2185b;
  --color-healing: #2e7d32;
  --color-healing-2: #00897b;
  --color-healing-3: #43a047;
  --color-healing-4: #80cbc4;
  --text-physical: #c64800;
  --text-arts: #026aa7;
  --text-true: #6a1b9a;
  --text-elemental: #ad1457;
}

.live-page--dark {
  --color-physical: #ffb74d;
  --color-arts: #4fc3f7;
  --color-true: #ce93d8;
  --color-elemental: #f06292;
  --color-healing: #66bb6a;
  --color-healing-2: #4db6ac;
  --color-healing-3: #81c784;
  --color-healing-4: #b2dfdb;
  --text-physical: #ffcc80;
  --text-arts: #81d4fa;
  --text-true: #e1bee7;
  --text-elemental: #f48fb1;
}

.tabular,
.live-table {
  font-variant-numeric: tabular-nums;
}

.command-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 12px;
}

.summary-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
}

.summary-panel {
  border-radius: 12px;
  padding: 12px 14px;
  background: rgb(var(--v-theme-surface-container-low));
  border: 1px solid rgba(var(--v-theme-outline-variant), 0.55);
}

.summary-panel--damage {
  border-inline-start: 3px solid rgb(var(--v-theme-primary));
}

.summary-panel--healing {
  border-inline-start: 3px solid var(--color-healing);
}

.summary-heading {
  display: inline-flex;
  align-items: center;
  font-size: 0.8125rem;
  font-weight: 600;
  color: rgb(var(--v-theme-primary));
}

.summary-heading--healing {
  color: var(--color-healing);
}

.hero-row {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 10px;
}

.hero-value {
  font-size: 1.7rem;
  font-weight: 600;
  line-height: 1.15;
  letter-spacing: -0.02em;
}

.sparkline {
  width: 104px;
  height: 28px;
  flex: 0 0 auto;
  overflow: visible;
}

.sparkline-stroke {
  fill: none;
  stroke-width: 1.75;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.sparkline--damage .sparkline-stroke {
  stroke: rgb(var(--v-theme-primary));
}

.sparkline--damage .sparkline-area {
  fill: rgba(var(--v-theme-primary), 0.14);
}

.sparkline--damage .sparkline-dot {
  fill: rgb(var(--v-theme-primary));
}

.sparkline--healing .sparkline-stroke {
  stroke: var(--color-healing);
}

.sparkline--healing .sparkline-area {
  fill: var(--color-healing);
  opacity: 0.15;
}

.sparkline--healing .sparkline-dot {
  fill: var(--color-healing);
}

.sub-metrics {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 6px 18px;
}

.sub-metric {
  display: inline-flex;
  align-items: baseline;
  gap: 6px;
}

.sub-label {
  font-size: 0.72rem;
  color: rgba(var(--v-theme-on-surface), 0.65);
}

.sub-value {
  font-size: 0.94rem;
  font-weight: 600;
}

.composition-bar {
  display: flex;
  height: 5px;
  border-radius: 999px;
  overflow: hidden;
  background: rgba(var(--v-theme-on-surface), 0.08);
  gap: 1px;
}

.composition-segment,
.row-bar-segment {
  display: block;
  height: 100%;
  transition: width 180ms ease;
}

.composition-legend {
  display: flex;
  flex-wrap: wrap;
  gap: 3px 10px;
  font-size: 0.72rem;
  line-height: 1.3;
  color: rgba(var(--v-theme-on-surface), 0.72);
}

.legend-item {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  white-space: nowrap;
}

.legend-name {
  max-width: 78px;
  overflow: hidden;
  text-overflow: ellipsis;
}

.legend-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex: 0 0 auto;
}

.type-physical {
  background-color: var(--color-physical);
}

.type-arts {
  background-color: var(--color-arts);
}

.type-true {
  background-color: var(--color-true);
}

.type-elemental {
  background-color: var(--color-elemental);
}

.type-healing,
.heal-tier-1 {
  background-color: var(--color-healing);
}

.heal-tier-2 {
  background-color: var(--color-healing-2);
}

.heal-tier-3 {
  background-color: var(--color-healing-3);
}

.heal-tier-4 {
  background-color: var(--color-healing-4);
}

.text-physical {
  color: var(--text-physical);
}

.text-arts {
  color: var(--text-arts);
}

.text-true {
  color: var(--text-true);
}

.text-elemental {
  color: var(--text-elemental);
}

.live-table th,
.live-table td {
  white-space: nowrap;
  padding-inline: 8px !important;
}

.live-table tbody td {
  padding-block: 6px !important;
}

.live-table th.sortable {
  cursor: pointer;
  user-select: none;
}

.live-table th.sortable:hover {
  color: rgb(var(--v-theme-primary));
}

.live-table td:not(.rank-col):not(.operator-col),
.live-table th:not(.rank-col):not(.operator-col) {
  text-align: right;
}

.rank-col {
  width: 36px;
  min-width: 36px;
  text-align: center !important;
  padding-inline: 6px 2px !important;
}

.sticky-rank,
.sticky-operator {
  position: sticky;
  background: rgb(var(--v-theme-surface));
  z-index: 1;
}

.live-table thead .sticky-rank,
.live-table thead .sticky-operator {
  z-index: 2;
}

.sticky-rank {
  left: 0;
}

.sticky-operator {
  left: 36px;
}

.rank-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 21px;
  height: 21px;
  border-radius: 6px;
  font-size: 0.72rem;
  font-weight: 600;
  color: rgba(var(--v-theme-on-surface), 0.65);
}

.rank-badge--top-1 {
  background: rgba(var(--v-theme-primary), 0.16);
  color: rgb(var(--v-theme-primary));
}

.rank-badge--top-2 {
  background: rgba(var(--v-theme-on-surface), 0.1);
  color: rgb(var(--v-theme-on-surface));
}

.rank-badge--top-3 {
  background: rgba(var(--v-theme-on-surface), 0.06);
  color: rgba(var(--v-theme-on-surface), 0.85);
}

.operator-col {
  min-width: 112px;
}

.operator-name {
  font-weight: 500;
  line-height: 1.25;
}

.row-bar {
  display: flex;
  height: 4px;
  margin-top: 3px;
  border-radius: 999px;
  overflow: hidden;
  background: rgba(var(--v-theme-on-surface), 0.08);
}

.primary-cell {
  font-weight: 600;
}

.cell-muted {
  color: rgba(var(--v-theme-on-surface), 0.38);
}

@media (max-width: 660px) {
  .summary-grid {
    grid-template-columns: minmax(0, 1fr);
  }
  .hero-value {
    font-size: 1.45rem;
  }
}
</style>
