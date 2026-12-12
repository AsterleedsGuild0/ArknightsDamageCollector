<script setup lang="ts">
import {
  mdiArrowDown,
  mdiArrowUp,
  mdiChartTimelineVariant,
  mdiChevronDown,
  mdiChevronRight,
  mdiClockOutline,
  mdiContentCopy,
  mdiHeartPulse,
  mdiMapMarkerRadiusOutline,
  mdiOpenInNew,
  mdiPause,
  mdiPlay,
  mdiRestore,
  mdiSwordCross,
  mdiTune,
} from '@mdi/js';
import { computed, ref, shallowRef, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useTheme } from 'vuetify';
import { copyText, type LiveRow, type OverlayExit } from '../api';
import { errorText } from '../i18n';
import { reportText } from '../report';
import { useLiveStore, type LiveTrendPoint } from '../stores/live';
import { useOverlayStore } from '../stores/overlay';

import { useLiveSorting, type DamageTypeKey, type SortKey } from '../liveControls';

type TrendMode = 'team' | 'operators';

interface SparklineGeometry {
  strokes: string[];
  areas: string[];
  dot: { x: number; y: number } | null;
  peak: number | null;
}

interface TrendSeries {
  id: string;
  label: string;
  color: string;
  axis: 'left' | 'right';
  dashed?: boolean;
  areaFill?: boolean;
  strokes: string[];
  areas: string[];
  points: { index: number; x: number; y: number; value: number }[];
  peak: number;
}

const { t, locale } = useI18n();
const theme = useTheme();
const isDark = computed(() => theme.global.current.value.dark);
const live = useLiveStore();
const overlay = useOverlayStore();

const { metric, sortKey, sortDesc, toggleSort, focusDamageType } = useLiveSorting();
const activeOnly = ref(false);
const expandedId = ref<string | null>(null);
const showTrend = ref(false);
const trendMode = ref<TrendMode>('team');
const hoveredIndex = ref<number | null>(null);
const selectedHistoryId = ref<number | null>(null);
const summaryNotice = ref<string | null>(null);
const summarySnackbar = ref(false);
const copiedReport = shallowRef<{ exit: OverlayExit; error: unknown } | null>(null);

const selectedRecord = computed(() =>
  selectedHistoryId.value === null
    ? null
    : (live.history.find((item) => item.id === selectedHistoryId.value) ?? null),
);
const viewingHistory = computed(() => selectedRecord.value !== null);
const viewSnapshot = computed(() =>
  selectedRecord.value ? selectedRecord.value.snapshot : live.snapshot,
);
const viewTrend = computed(() => (selectedRecord.value ? selectedRecord.value.trend : live.trend));
const viewPeakDps = computed(() =>
  selectedRecord.value ? selectedRecord.value.peakDps : live.peakDps,
);
const viewPeakHps = computed(() =>
  selectedRecord.value ? selectedRecord.value.peakHps : live.peakHps,
);
const viewOperatorPeaks = computed(() =>
  selectedRecord.value ? selectedRecord.value.operatorPeaks : live.operatorPeaks,
);

watch(
  () => live.history,
  (list) => {
    if (
      selectedHistoryId.value !== null &&
      !list.some((item) => item.id === selectedHistoryId.value)
    ) {
      selectedHistoryId.value = null;
    }
  },
);

watch(
  () => viewSnapshot.value.rows,
  (next) => {
    if (expandedId.value && !next.some((row) => row.id === expandedId.value)) {
      expandedId.value = null;
    }
  },
);

watch(
  () => viewTrend.value.length,
  (len) => {
    if (len < 2) {
      showTrend.value = false;
      hoveredIndex.value = null;
    } else if (hoveredIndex.value !== null && hoveredIndex.value >= len) {
      hoveredIndex.value = null;
    }
  },
);

function focusHealer(id: string) {
  if (id === '__other__') return;
  metric.value = 'healing';
  expandedId.value = expandedId.value === id ? null : id;
}

function toggleExpand(id: string) {
  expandedId.value = expandedId.value === id ? null : id;
}

const resume = computed(
  () => live.snapshot.phase === 'paused' || (live.isMacos && live.snapshot.phase === 'error'),
);
const pauseLabel = computed(() => {
  if (live.isMacos) return t(resume.value ? 'live.resume' : 'live.pause');
  return t(resume.value ? 'live.resumeDisplay' : 'live.pauseDisplay');
});

const phaseDotClass = computed(() => {
  if (viewingHistory.value) return 'phase-dot--history';
  switch (live.snapshot.phase) {
    case 'live':
      return 'phase-dot--live';
    case 'error':
      return 'phase-dot--error';
    case 'paused':
    case 'battlePaused':
    case 'uncertain':
    case 'spectating':
    case 'delayed':
    case 'stalled':
      return 'phase-dot--warn';
    case 'starting':
    case 'syncing':
      return 'phase-dot--sync';
    default:
      return 'phase-dot--idle';
  }
});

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

function niceCeiling(maxValue: number): number {
  const safe = Math.max(1, maxValue);
  const magnitude = Math.pow(10, Math.floor(Math.log10(safe)));
  const factor =
    [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10].find((step) => step * magnitude >= safe) ?? 10;
  return factor * magnitude;
}

function formatAxisRate(value: number): string {
  if (!Number.isFinite(value)) return '—';
  if (value === 0) return '0';
  if (value % 1 !== 0) return `${oneDecimalFormat.value.format(value)}/s`;
  return `${intFormat.value.format(value)}/s`;
}

function healingShare(row: LiveRow): number | null {
  const total = viewSnapshot.value.totalHealing;
  if (row.healing === null || total === null) return null;
  return total > 0 ? row.healing / total : 0;
}

function operatorPeakDps(id: string): number | null {
  return viewOperatorPeaks.value[id]?.dps ?? null;
}

function operatorPeakHps(id: string): number | null {
  return viewOperatorPeaks.value[id]?.hps ?? null;
}

const secondsLabel = computed(() =>
  viewSnapshot.value.gameSeconds === null
    ? '—'
    : t('live.secondsValue', {
        seconds: oneDecimalFormat.value.format(viewSnapshot.value.gameSeconds),
      }),
);

const secondsExactTitle = computed(() =>
  viewSnapshot.value.gameSeconds === null
    ? undefined
    : t('live.secondsValue', {
        seconds: exactFormat.value.format(viewSnapshot.value.gameSeconds),
      }),
);

const observed = computed(() =>
  viewSnapshot.value.observedAt === null
    ? '—'
    : timeFormat.value.format(viewSnapshot.value.observedAt),
);

const boardUnitsById = computed(() => {
  const map = new Map<string, { col: number; row: number; height: number }[]>();
  const board = viewSnapshot.value.board;
  if (board) {
    for (const unit of board.units) {
      const list = map.get(unit.key);
      if (list) list.push(unit);
      else map.set(unit.key, [unit]);
    }
  }
  return map;
});

const boardSummaryTitle = computed(() => {
  const board = viewSnapshot.value.board;
  if (!board) return undefined;
  return `${board.level} (${board.width}×${board.height})`;
});

function unitDeploymentInfo(id: string) {
  const units = boardUnitsById.value.get(id);
  if (!units || units.length === 0) return null;
  const tiles = units.map((unit) => ({
    key: `${unit.col}-${unit.row}-${unit.height}`,
    tile: t('live.boardTile', { col: unit.col, row: unit.row }),
    elevation: t(unit.height === 1 ? 'live.highGround' : 'live.lowGround'),
  }));
  const places = tiles.map((item) => `${item.tile} · ${item.elevation}`).join(' / ');
  const summary =
    units.length > 1
      ? `${t('live.deployed')} ×${units.length} · ${places} · ${t('live.combinedCopies', { count: units.length })}`
      : `${t('live.deployed')} · ${places}`;
  return { count: units.length, tiles, summary };
}

const damageActiveCount = computed(
  () => viewSnapshot.value.rows.filter((row) => row.total > 0).length,
);
const healingActiveCount = computed(
  () => viewSnapshot.value.rows.filter((row) => (row.healing ?? 0) > 0).length,
);
const tableColumnCount = computed(() => (metric.value === 'damage' ? 10 : 8));

/** Team damage composition by type for the stacked bar and interactive legend. */
const composition = computed(() => {
  const sums = { physical: 0, arts: 0, trueDamage: 0, elemental: 0 };
  for (const row of viewSnapshot.value.rows) {
    sums.physical += row.physical;
    sums.arts += row.arts;
    sums.trueDamage += row.trueDamage;
    sums.elemental += row.elemental;
  }
  const total = sums.physical + sums.arts + sums.trueDamage + sums.elemental;
  if (total <= 0) return [];
  return (
    [
      {
        key: 'physical' as DamageTypeKey,
        label: t('live.physical'),
        value: sums.physical,
        cls: 'type-physical',
        textCls: 'text-physical',
      },
      {
        key: 'arts' as DamageTypeKey,
        label: t('live.arts'),
        value: sums.arts,
        cls: 'type-arts',
        textCls: 'text-arts',
      },
      {
        key: 'trueDamage' as DamageTypeKey,
        label: t('live.trueDamage'),
        value: sums.trueDamage,
        cls: 'type-true',
        textCls: 'text-true',
      },
      {
        key: 'elemental' as DamageTypeKey,
        label: t('live.elemental'),
        value: sums.elemental,
        cls: 'type-elemental',
        textCls: 'text-elemental',
      },
    ] as const
  )
    .filter((item) => item.value > 0)
    .map((item) => ({ ...item, percent: (item.value / total) * 100 }));
});

const healerClasses = ['heal-tier-1', 'heal-tier-2', 'heal-tier-3', 'heal-tier-4'] as const;

/** Top healers breakdown for the symmetric healing distribution bar and clickable legend. */
const healingComposition = computed(() => {
  const total = viewSnapshot.value.totalHealing;
  if (total === null || total <= 0) return [];
  const healers = viewSnapshot.value.rows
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
  width = 120,
  height = 34,
  sharedCeiling?: number,
): SparklineGeometry {
  const padY = 4;
  const usableHeight = height - padY * 2;
  const validValues = points
    .map(pick)
    .filter((value): value is number => value !== null && Number.isFinite(value));
  if (validValues.length < 2) return { strokes: [], areas: [], dot: null, peak: null };
  const start = points[0].seconds;
  const span = Math.max(1, points[points.length - 1].seconds - start);
  const peak = Math.max(...validValues);
  const ceiling = Math.max(sharedCeiling ?? peak, 1);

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
  return { strokes, areas, dot, peak };
}

const dpsSparkline = computed(() => buildSparkline(viewTrend.value, (point) => point.recentDps));
const hpsSparkline = computed(() => buildSparkline(viewTrend.value, (point) => point.recentHps));
const displayPeakDps = computed(() => viewPeakDps.value ?? dpsSparkline.value.peak);
const displayPeakHps = computed(() => viewPeakHps.value ?? hpsSparkline.value.peak);
const hasTrend = computed(
  () => dpsSparkline.value.strokes.length > 0 || hpsSparkline.value.strokes.length > 0,
);

const CHART_WIDTH = 820;
const CHART_HEIGHT = 172;
const PLOT_LEFT = 62;
const PLOT_TOP = 22;
const PLOT_BOTTOM = 146;
const PLOT_HEIGHT = PLOT_BOTTOM - PLOT_TOP;

const operatorPaletteLight = ['#3949ab', '#e65100', '#7b1fa2', '#0277bd', '#d81b60'];
const operatorPaletteDark = ['#8c9eff', '#ffb74d', '#ce93d8', '#4fc3f7', '#f06292'];
const healerPaletteLight = ['#1b7f4b', '#00897b'];
const healerPaletteDark = ['#4ade80', '#2dd4bf'];

const trendChart = computed(() => {
  const points = viewTrend.value;
  if (points.length < 2) return null;
  const start = points[0].seconds;
  const end = points[points.length - 1].seconds;
  const span = Math.max(1, end - start);

  const dpsColor = isDark.value ? '#8c9eff' : '#3d5afe';
  const hpsColor = isDark.value ? '#4ade80' : '#1b7f4b';

  type RawSeries = {
    id: string;
    label: string;
    color: string;
    axis: 'left' | 'right';
    dashed?: boolean;
    areaFill?: boolean;
    pick: (point: LiveTrendPoint) => number | null;
  };
  let defs: RawSeries[];
  let leftAxisTitle = 'DPS';
  let leftAxisColor = dpsColor;
  let rightAxisTitle: string | null = null;
  const rightAxisColor = hpsColor;

  if (trendMode.value === 'team') {
    const hasHps = points.some((p) => p.recentHps !== null && Number.isFinite(p.recentHps));
    defs = [
      {
        id: 'team-dps',
        label: t('live.recent'),
        color: dpsColor,
        axis: 'left',
        areaFill: true,
        pick: (p) => p.recentDps,
      },
    ];
    if (hasHps) {
      defs.push({
        id: 'team-hps',
        label: t('live.recentHps'),
        color: hpsColor,
        axis: 'right',
        areaFill: true,
        pick: (p) => p.recentHps,
      });
      rightAxisTitle = 'HPS';
    }
  } else if (metric.value === 'all') {
    const dmgPalette = isDark.value ? operatorPaletteDark : operatorPaletteLight;
    const healPalette = isDark.value ? healerPaletteDark : healerPaletteLight;
    const topDamage = [...viewSnapshot.value.rows]
      .filter((row) => row.total > 0)
      .sort((a, b) => b.total - a.total || a.id.localeCompare(b.id))
      .slice(0, 3);
    const topHeal = [...viewSnapshot.value.rows]
      .filter((row) => (row.healing ?? 0) > 0)
      .sort((a, b) => (b.healing ?? 0) - (a.healing ?? 0) || a.id.localeCompare(b.id))
      .slice(0, 2);

    const damageDefs: RawSeries[] = topDamage.map((row, idx) => ({
      id: `dps-${row.id}`,
      label: row.name,
      color: dmgPalette[idx % dmgPalette.length],
      axis: 'left',
      pick: (p) => p.operators[row.id]?.dps ?? null,
    }));
    const healDefs: RawSeries[] = topHeal.map((row, idx) => ({
      id: `hps-${row.id}`,
      label: `${row.name} (HPS)`,
      color: healPalette[idx % healPalette.length],
      axis: damageDefs.length > 0 ? 'right' : 'left',
      dashed: damageDefs.length > 0,
      pick: (p) => p.operators[row.id]?.hps ?? null,
    }));
    defs = [...damageDefs, ...healDefs];
    if (damageDefs.length > 0 && healDefs.length > 0) {
      rightAxisTitle = 'HPS';
    } else if (damageDefs.length === 0 && healDefs.length > 0) {
      leftAxisTitle = 'HPS';
      leftAxisColor = hpsColor;
    }
  } else {
    const useHealing = metric.value === 'healing';
    leftAxisTitle = useHealing ? 'HPS' : 'DPS';
    leftAxisColor = useHealing ? hpsColor : dpsColor;
    const palette = isDark.value ? operatorPaletteDark : operatorPaletteLight;
    const topRows = [...viewSnapshot.value.rows]
      .filter((row) => (useHealing ? (row.healing ?? 0) > 0 : row.total > 0))
      .sort((a, b) =>
        useHealing
          ? (b.healing ?? 0) - (a.healing ?? 0) || a.id.localeCompare(b.id)
          : b.total - a.total || a.id.localeCompare(b.id),
      )
      .slice(0, 5);
    defs = topRows.map((row, idx) => ({
      id: row.id,
      label: row.name,
      color: palette[idx % palette.length],
      axis: 'left',
      pick: (p) => {
        const entry = p.operators[row.id];
        return entry ? (useHealing ? entry.hps : entry.dps) : null;
      },
    }));
  }

  let leftMax = 0;
  let rightMax = 0;
  let hasRightPoints = false;
  for (const def of defs) {
    for (const point of points) {
      const value = def.pick(point);
      if (value !== null && Number.isFinite(value)) {
        if (def.axis === 'right') {
          hasRightPoints = true;
          if (value > rightMax) rightMax = value;
        } else if (value > leftMax) {
          leftMax = value;
        }
      }
    }
  }

  const dualAxis = rightAxisTitle !== null && hasRightPoints;
  const plotRight = dualAxis ? 758 : 808;
  const plotWidth = plotRight - PLOT_LEFT;
  const leftCeiling = niceCeiling(leftMax);
  const rightCeiling = dualAxis ? niceCeiling(rightMax) : null;

  const series: TrendSeries[] = defs
    .map((def) => {
      const ceiling = def.axis === 'right' && rightCeiling !== null ? rightCeiling : leftCeiling;
      const segments: { x: number; y: number }[][] = [];
      const plotted: { index: number; x: number; y: number; value: number }[] = [];
      let current: { x: number; y: number }[] = [];
      let peak = 0;
      points.forEach((point, index) => {
        const val = def.pick(point);
        if (val !== null && Number.isFinite(val)) {
          if (val > peak) peak = val;
          const x = PLOT_LEFT + ((point.seconds - start) / span) * plotWidth;
          const y = PLOT_BOTTOM - (Math.max(0, val) / ceiling) * PLOT_HEIGHT;
          const rx = Number(x.toFixed(1));
          const ry = Number(y.toFixed(1));
          current.push({ x: rx, y: ry });
          plotted.push({ index, x: rx, y: ry, value: val });
        } else if (current.length > 0) {
          segments.push(current);
          current = [];
        }
      });
      if (current.length > 0) segments.push(current);
      const strokes: string[] = [];
      const areas: string[] = [];
      for (const seg of segments) {
        if (seg.length >= 2) {
          const d = seg.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x} ${pt.y}`).join(' ');
          strokes.push(d);
          if (def.areaFill) {
            areas.push(
              `${d} L${seg[seg.length - 1].x} ${PLOT_BOTTOM} L${seg[0].x} ${PLOT_BOTTOM} Z`,
            );
          }
        }
      }
      return {
        id: def.id,
        label: def.label,
        color: def.color,
        axis: def.axis,
        dashed: def.dashed,
        areaFill: def.areaFill,
        strokes,
        areas,
        points: plotted,
        peak,
      };
    })
    .filter((item) => item.points.length > 0);

  if (series.length === 0) return null;

  return {
    start,
    end,
    midSeconds: (start + end) / 2,
    dualAxis,
    plotRight,
    plotWidth,
    leftCeiling,
    rightCeiling,
    leftAxisTitle,
    leftAxisColor,
    rightAxisTitle,
    rightAxisColor,
    series,
    xs: points.map((p) =>
      Number((PLOT_LEFT + ((p.seconds - start) / span) * plotWidth).toFixed(1)),
    ),
  };
});

function onChartMove(event: MouseEvent) {
  const chart = trendChart.value;
  if (!chart) return;
  const svg = event.currentTarget as SVGSVGElement;
  const rect = svg.getBoundingClientRect();
  if (rect.width <= 0) return;
  const svgX = ((event.clientX - rect.left) / rect.width) * CHART_WIDTH;
  let nearest = 0;
  let bestDist = Infinity;
  for (let i = 0; i < chart.xs.length; i++) {
    const dist = Math.abs(chart.xs[i] - svgX);
    if (dist < bestDist) {
      bestDist = dist;
      nearest = i;
    }
  }
  hoveredIndex.value = nearest;
}

const hoveredReadout = computed(() => {
  const chart = trendChart.value;
  const idx = hoveredIndex.value;
  if (!chart || idx === null || !viewTrend.value[idx]) return null;
  const point = viewTrend.value[idx];
  return {
    x: chart.xs[idx],
    secondsLabel: t('live.secondsValue', {
      seconds: oneDecimalFormat.value.format(point.seconds),
    }),
    entries: chart.series.map((s) => {
      const hit = s.points.find((pt) => pt.index === idx);
      return {
        id: s.id,
        label: s.label,
        color: s.color,
        axis: s.axis,
        dashed: s.dashed,
        value: hit ? hit.value : null,
        y: hit?.y,
      };
    }),
  };
});

function sortValue(row: LiveRow, key: SortKey): number | null {
  if (key === 'healingShare') return healingShare(row);
  if (key === 'peakHps') return operatorPeakHps(row.id);
  return row[key];
}

const rows = computed(() => {
  const source = activeOnly.value
    ? viewSnapshot.value.rows.filter((row) => {
        if (metric.value === 'damage') return row.total > 0;
        if (metric.value === 'healing') return (row.healing ?? 0) > 0;
        return row.total > 0 || (row.healing ?? 0) > 0;
      })
    : viewSnapshot.value.rows;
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
    dmgShare: row.share,
    healShare: healingShare(row),
    deployment: unitDeploymentInfo(row.id),
    peakDps: operatorPeakDps(row.id),
    peakHps: operatorPeakHps(row.id),
  })),
);

function rankBadgeClass(row: LiveRow, index: number): string {
  if (!sortDesc.value || index >= 3) return '';
  const value = sortValue(row, sortKey.value);
  return value !== null && value > 0 ? `rank-badge--top-${index + 1}` : '';
}

const maxDamage = computed(() => {
  let peak = 0;
  for (const row of rows.value) {
    if (row.total > peak) peak = row.total;
  }
  return peak;
});

const maxHealing = computed(() => {
  let peak = 0;
  for (const row of rows.value) {
    const val = row.healing ?? 0;
    if (val > peak) peak = val;
  }
  return peak;
});

const sharedRowPeak = computed(() => Math.max(maxDamage.value, maxHealing.value));

function damageSegments(row: LiveRow) {
  const denominator = metric.value === 'all' ? sharedRowPeak.value : maxDamage.value;
  if (denominator <= 0 || row.total <= 0) return [];
  const scale = (row.total / denominator) * 100;
  return [
    { key: 'physical', cls: 'type-physical', width: (row.physical / row.total) * scale },
    { key: 'arts', cls: 'type-arts', width: (row.arts / row.total) * scale },
    { key: 'trueDamage', cls: 'type-true', width: (row.trueDamage / row.total) * scale },
    { key: 'elemental', cls: 'type-elemental', width: (row.elemental / row.total) * scale },
  ].filter((seg) => seg.width > 0);
}

function healingBarWidth(row: LiveRow): number {
  const denominator = metric.value === 'all' ? sharedRowPeak.value : maxHealing.value;
  if (denominator <= 0 || !row.healing || row.healing <= 0) return 0;
  return (row.healing / denominator) * 100;
}

function operatorDamageBreakdown(row: LiveRow) {
  if (row.total <= 0) return [];
  return [
    {
      key: 'physical',
      label: t('live.physical'),
      value: row.physical,
      cls: 'type-physical',
      textCls: 'text-physical',
    },
    { key: 'arts', label: t('live.arts'), value: row.arts, cls: 'type-arts', textCls: 'text-arts' },
    {
      key: 'trueDamage',
      label: t('live.trueDamage'),
      value: row.trueDamage,
      cls: 'type-true',
      textCls: 'text-true',
    },
    {
      key: 'elemental',
      label: t('live.elemental'),
      value: row.elemental,
      cls: 'type-elemental',
      textCls: 'text-elemental',
    },
  ]
    .filter((item) => item.value > 0)
    .map((item) => ({ ...item, percent: (item.value / row.total) * 100 }));
}

const expandedSparklines = computed(() => {
  const id = expandedId.value;
  if (!id) return null;
  const points = viewTrend.value;
  const dpsValues = points
    .map((p) => p.operators[id]?.dps ?? null)
    .filter((v): v is number => v !== null && Number.isFinite(v));
  const hpsValues = points
    .map((p) => p.operators[id]?.hps ?? null)
    .filter((v): v is number => v !== null && Number.isFinite(v));
  const hasDps = dpsValues.some((v) => v > 0);
  const hasHps = hpsValues.some((v) => v > 0);
  // Share one physical vertical ceiling when DPS and HPS share the same axis-less waveform box.
  const sharedCeiling = Math.max(
    hasDps ? Math.max(...dpsValues) : 0,
    hasHps ? Math.max(...hpsValues) : 0,
    1,
  );
  const dps = hasDps
    ? buildSparkline(points, (p) => p.operators[id]?.dps ?? null, 220, 50, sharedCeiling)
    : null;
  const hps = hasHps
    ? buildSparkline(points, (p) => p.operators[id]?.hps ?? null, 220, 50, sharedCeiling)
    : null;
  if (!dps && !hps) return null;
  return { dps, hps, both: Boolean(dps && hps) };
});

function attribution(snapshot: typeof viewSnapshot.value) {
  if (!snapshot.rows.length || snapshot.estimated === false) return '';
  return t(snapshot.estimated ? 'live.estimated' : 'live.unverified');
}

async function copyBattleSummary() {
  const snap = viewSnapshot.value;
  if (snap.rows.length === 0) return;
  const headerParts: string[] = [];
  if (snap.round !== null) {
    headerParts.push(
      t('live.group', { number: snap.round }) +
        (snap.groupState ? ` · ${t(`live.groups.${snap.groupState}`)}` : ''),
    );
  }
  const quality = attribution(snap);
  if (quality) headerParts.push(quality);
  if (snap.gameSeconds !== null) headerParts.push(secondsLabel.value);
  const lines = [
    headerParts.join(' | '),
    `${t('live.damageSummary')}: ${formatAmount(snap.total)} (${t('live.average')} ${formatRate(snap.averageDps)}, ${t('live.recent')} ${formatRate(snap.recentDps)}, ${t('live.peakDps')} ${formatRate(displayPeakDps.value)})`,
  ];
  if (snap.totalHealing !== null) {
    lines.push(
      `${t('live.healingSummary')}: ${formatAmount(snap.totalHealing)} (${t('live.averageHps')} ${formatRate(snap.averageHps)}, ${t('live.recentHps')} ${formatRate(snap.recentHps)}, ${t('live.peakHps')} ${formatRate(displayPeakHps.value)})`,
    );
  }
  lines.push('');
  const list = rows.value.slice(0, 12);
  list.forEach((row, index) => {
    const copies = unitDeploymentInfo(row.id)?.count ?? 0;
    const label = copies > 1 ? `${row.name} ×${copies}` : row.name;
    if (metric.value === 'damage') {
      lines.push(
        `${index + 1}. ${label} — ${formatAmount(row.total)} (${formatShare(row.share)}, ${formatRate(row.averageDps)})`,
      );
    } else if (metric.value === 'healing') {
      lines.push(
        `${index + 1}. ${label} — ${formatAmount(row.healing)} (${formatShare(healingShare(row))}, ${formatRate(row.averageHps)})`,
      );
    } else {
      lines.push(
        `${index + 1}. ${label} — ${t('live.operatorDamage')} ${formatAmount(row.total)} (${formatShare(row.share)}) | ${t('live.operatorHealing')} ${formatAmount(row.healing)} (${formatShare(healingShare(row))})`,
      );
    }
  });
  try {
    await copyText(lines.join('\n'));
    summaryNotice.value = t('live.summaryCopied');
    summarySnackbar.value = true;
  } catch (cause) {
    summaryNotice.value = errorText(cause);
    summarySnackbar.value = true;
  }
}

function isCurrentExit(exit: OverlayExit) {
  const current = overlay.exit;
  return current?.id === exit.id && current.message === exit.message;
}

const reportCopyNote = computed(() => {
  const result = copiedReport.value;
  if (result === null || !isCurrentExit(result.exit)) return null;
  return result.error === null ? t('report.copied') : errorText(result.error);
});

async function copyExitReport() {
  const exit = overlay.exit;
  if (exit === null) return;
  let error: unknown = null;
  try {
    await copyText(reportText(exit));
  } catch (cause) {
    error = cause;
  }
  if (isCurrentExit(exit)) copiedReport.value = { exit, error };
}

const snapshotWarning = computed(() =>
  live.snapshot.detail && live.snapshot.phase !== 'error' ? live.snapshot.detail : null,
);

const errorMessages = computed(() => {
  const list: string[] = [];
  const push = (text: string | null | undefined) => {
    const clean = text?.trim();
    if (clean && !list.includes(clean)) list.push(clean);
  };
  if (live.snapshot.phase === 'error') {
    const { diagnostic, detail } = live.snapshot;
    const label = diagnostic ? t('live.diagnostics.' + diagnostic) : null;
    push([label, detail].filter(Boolean).join(' · '));
  }
  push(live.error);
  push(overlay.error);
  push(overlay.exit?.message);
  return list;
});
</script>

<template>
  <div class="live-page" :class="{ 'live-page--dark': isDark }">
    <!-- Top Session Command Strip (cleanly directly on canvas, zero card-in-card clutter) -->
    <div class="session-bar mb-3">
      <div class="d-flex align-center flex-wrap ga-1-5">
        <span
          :class="['phase-dot', phaseDotClass]"
          :title="viewingHistory ? t('live.viewingHistory') : live.label"
        />

        <v-menu v-if="live.history.length > 0" location="bottom start">
          <template #activator="{ props }">
            <v-btn
              v-bind="props"
              size="small"
              :variant="viewingHistory ? 'flat' : 'tonal'"
              :color="viewingHistory ? 'warning' : 'primary'"
              :append-icon="mdiChevronDown"
              :title="t('live.roundHistory')"
              class="round-pill tabular"
            >
              <template v-if="viewSnapshot.round !== null">
                {{ t('live.group', { number: viewSnapshot.round }) }}
                <template v-if="viewingHistory"> · {{ t('live.viewingHistory') }}</template>
                <template v-else-if="viewSnapshot.groupState">
                  · {{ t(`live.groups.${viewSnapshot.groupState}`) }}</template
                >
              </template>
              <template v-else>{{ t('live.roundHistory') }}</template>
            </v-btn>
          </template>
          <v-list density="compact" min-width="230">
            <v-list-item
              :active="selectedHistoryId === null"
              color="primary"
              @click="selectedHistoryId = null"
            >
              <v-list-item-title class="tabular font-weight-medium">
                <template v-if="live.snapshot.round !== null">
                  {{ t('live.group', { number: live.snapshot.round }) }}
                  <template v-if="live.snapshot.groupState">
                    · {{ t(`live.groups.${live.snapshot.groupState}`) }}</template
                  >
                </template>
                <template v-else>{{ live.label }}</template>
              </v-list-item-title>
              <v-list-item-subtitle class="tabular">
                <template v-if="attribution(live.snapshot)"
                  >{{ attribution(live.snapshot) }} ·
                </template>
                {{ formatAmount(live.snapshot.total) }}
                <template v-if="live.snapshot.totalHealing !== null">
                  · {{ formatAmount(live.snapshot.totalHealing) }}</template
                >
              </v-list-item-subtitle>
            </v-list-item>
            <v-divider />
            <v-list-item
              v-for="item in live.history"
              :key="item.id"
              :active="selectedHistoryId === item.id"
              color="primary"
              @click="selectedHistoryId = item.id"
            >
              <v-list-item-title class="tabular">
                {{ t('live.group', { number: item.round }) }}
                <template v-if="item.snapshot.groupState">
                  · {{ t(`live.groups.${item.snapshot.groupState}`) }}</template
                >
              </v-list-item-title>
              <v-list-item-subtitle class="tabular">
                <template v-if="attribution(item.snapshot)"
                  >{{ attribution(item.snapshot) }} ·
                </template>
                {{ formatAmount(item.snapshot.total) }}
                <template v-if="item.snapshot.totalHealing !== null">
                  · {{ formatAmount(item.snapshot.totalHealing) }}</template
                >
                <template v-if="item.snapshot.gameSeconds !== null">
                  ·
                  {{
                    t('live.secondsValue', {
                      seconds: oneDecimalFormat.format(item.snapshot.gameSeconds),
                    })
                  }}</template
                >
              </v-list-item-subtitle>
            </v-list-item>
          </v-list>
        </v-menu>

        <v-chip
          v-else-if="viewSnapshot.round !== null"
          size="small"
          variant="tonal"
          color="primary"
          class="tabular font-weight-medium"
        >
          {{ t('live.group', { number: viewSnapshot.round })
          }}<template v-if="viewSnapshot.groupState">
            · {{ t(`live.groups.${viewSnapshot.groupState}`) }}</template
          >
        </v-chip>

        <v-chip
          v-if="attribution(viewSnapshot)"
          size="small"
          variant="tonal"
          :color="viewSnapshot.estimated ? 'warning' : undefined"
          :title="t(viewSnapshot.estimated ? 'settings.estimateHint' : 'live.unverifiedHint')"
        >
          {{ attribution(viewSnapshot) }}
        </v-chip>
        <v-btn
          v-if="viewingHistory"
          size="small"
          variant="tonal"
          color="primary"
          :prepend-icon="mdiRestore"
          @click="selectedHistoryId = null"
        >
          {{ t('live.backToLive') }}
        </v-btn>

        <v-chip
          size="small"
          variant="tonal"
          :prepend-icon="mdiClockOutline"
          :title="secondsExactTitle"
          class="tabular"
        >
          {{ secondsLabel }}
        </v-chip>

        <v-chip
          v-if="viewSnapshot.board && viewSnapshot.board.units.length > 0"
          size="small"
          variant="tonal"
          color="teal"
          :prepend-icon="mdiMapMarkerRadiusOutline"
          :title="boardSummaryTitle"
          class="tabular"
        >
          {{ t('live.boardDeployed', { count: viewSnapshot.board.units.length }) }}
        </v-chip>

        <span class="text-caption text-medium-emphasis tabular">
          {{ t('live.updated', { time: observed }) }}
        </span>
      </div>

      <div class="d-flex align-center flex-wrap ga-1-5">
        <v-btn
          v-if="!overlay.running"
          size="small"
          :prepend-icon="mdiPlay"
          variant="flat"
          color="primary"
          class="session-action"
          :disabled="overlay.busy"
          :loading="overlay.busy"
          @click="live.start"
          >{{ t(live.isMacos ? 'live.start' : 'live.startOverlay') }}</v-btn
        >
        <v-btn
          v-else
          size="small"
          :prepend-icon="resume ? mdiPlay : mdiPause"
          variant="flat"
          color="primary"
          class="session-action"
          :loading="live.busy"
          @click="live.action(resume ? 'resume' : 'pause')"
        >
          {{ pauseLabel }}
        </v-btn>
        <v-btn
          size="small"
          :prepend-icon="mdiOpenInNew"
          variant="tonal"
          class="session-action"
          :disabled="!overlay.running || live.busy"
          @click="live.action('showGame')"
          >{{ t('live.showGame') }}</v-btn
        >
        <v-btn
          size="small"
          :prepend-icon="mdiTune"
          :variant="overlay.editing ? 'flat' : 'tonal'"
          :color="overlay.editing ? 'success' : undefined"
          class="session-action"
          :disabled="!overlay.running || overlay.busy || overlay.changingEdit"
          :loading="overlay.changingEdit"
          @click="overlay.setEdit(!overlay.editing)"
          >{{ t('live.editOverlay') }}</v-btn
        >
      </div>
    </div>

    <v-alert v-if="snapshotWarning" type="warning" variant="tonal" density="compact" class="mb-3">{{
      snapshotWarning
    }}</v-alert>
    <v-alert
      v-if="errorMessages.length > 0 || overlay.failed"
      type="error"
      variant="tonal"
      density="compact"
      class="mb-3"
    >
      <template v-if="errorMessages.length > 0">
        <div v-for="message in errorMessages" :key="message">{{ message }}</div>
      </template>
      <div v-else>{{ t('control.exitedSilently') }}</div>
      <p v-if="overlay.failed && overlay.exit" class="text-caption mt-2">
        {{ t('report.contents') }}
      </p>
      <div v-if="overlay.failed && overlay.exit" class="d-flex align-center flex-wrap ga-2 mt-1">
        <v-btn :prepend-icon="mdiContentCopy" variant="text" size="small" @click="copyExitReport">
          {{ t('report.copy') }}
        </v-btn>
        <span v-if="reportCopyNote" class="text-caption">{{ reportCopyNote }}</span>
      </div>
    </v-alert>

    <!-- Elevated Dual Hero Telemetry Cards -->
    <div class="telemetry-grid mb-3">
      <!-- Team Damage Card -->
      <section class="telemetry-card telemetry-card--damage">
        <div class="telemetry-card-head">
          <div class="telemetry-title telemetry-title--damage">
            <span class="title-badge title-badge--damage">
              <v-icon :icon="mdiSwordCross" size="14" />
            </span>
            <span>{{ t('live.damageSummary') }}</span>
          </div>
          <span v-if="damageActiveCount > 0" class="count-pill tabular">
            {{ t('live.operatorsCount', { count: damageActiveCount }) }}
          </span>
        </div>

        <div class="hero-row">
          <div
            class="hero-value tabular"
            :class="{ 'text-medium-emphasis': viewSnapshot.total === null }"
            :title="formatExact(viewSnapshot.total)"
          >
            {{ formatAmount(viewSnapshot.total) }}
          </div>
          <button
            v-if="dpsSparkline.strokes.length > 0"
            type="button"
            class="sparkline-btn"
            :title="`${t('live.trendChart')} · ${t('live.peakDps')} ${formatRate(displayPeakDps)}`"
            @click="
              trendMode = 'team';
              showTrend = !showTrend;
            "
          >
            <svg class="sparkline sparkline--damage" viewBox="0 0 120 34" aria-hidden="true">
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
                r="2.6"
                class="sparkline-dot"
              />
            </svg>
          </button>
        </div>

        <div class="kpi-strip">
          <div class="kpi-cell">
            <span class="kpi-label">{{ t('live.average') }}</span>
            <span
              class="kpi-value tabular"
              :class="{ 'text-medium-emphasis': viewSnapshot.averageDps === null }"
              :title="formatExact(viewSnapshot.averageDps, '/s')"
            >
              {{ formatRate(viewSnapshot.averageDps) }}
            </span>
          </div>
          <div class="kpi-cell">
            <span class="kpi-label">{{ t('live.recent') }}</span>
            <span
              class="kpi-value tabular"
              :class="
                viewSnapshot.recentDps === null ? 'text-medium-emphasis' : 'kpi-value--emphasis'
              "
              :title="formatExact(viewSnapshot.recentDps, '/s')"
            >
              {{ formatRate(viewSnapshot.recentDps) }}
            </span>
          </div>
          <div class="kpi-cell">
            <span class="kpi-label">{{ t('live.peakDps') }}</span>
            <span
              class="kpi-value tabular"
              :class="{ 'text-medium-emphasis': displayPeakDps === null }"
              :title="formatExact(displayPeakDps, '/s')"
            >
              {{ formatRate(displayPeakDps) }}
            </span>
          </div>
        </div>

        <div v-if="composition.length > 0" class="breakdown-section">
          <div class="composition-bar">
            <span
              v-for="item in composition"
              :key="item.key"
              :class="['composition-segment', item.cls]"
              :style="{ width: `${item.percent}%` }"
              :title="`${item.label}: ${formatExact(item.value)} (${oneDecimalFormat.format(item.percent)}%)`"
            />
          </div>
          <div class="composition-legend">
            <button
              v-for="item in composition"
              :key="item.key"
              type="button"
              class="legend-item legend-btn tabular"
              :class="{ 'legend-btn--active': metric === 'damage' && sortKey === item.key }"
              :title="`${item.label}: ${formatExact(item.value)} (${oneDecimalFormat.format(item.percent)}%)`"
              @click="focusDamageType(item.key)"
            >
              <span :class="['legend-dot', item.cls]" />
              <span>{{ item.label }}</span>
              <strong :class="item.textCls">{{ formatAmount(item.value) }}</strong>
              <span class="legend-pct">{{ oneDecimalFormat.format(item.percent) }}%</span>
            </button>
          </div>
        </div>
      </section>

      <!-- Team Healing Card -->
      <section class="telemetry-card telemetry-card--healing">
        <div class="telemetry-card-head">
          <div class="telemetry-title telemetry-title--healing">
            <span class="title-badge title-badge--healing">
              <v-icon :icon="mdiHeartPulse" size="14" />
            </span>
            <span>{{ t('live.healingSummary') }}</span>
          </div>
          <span v-if="healingActiveCount > 0" class="count-pill tabular">
            {{ t('live.operatorsCount', { count: healingActiveCount }) }}
          </span>
        </div>

        <div class="hero-row">
          <div
            class="hero-value tabular"
            :class="{ 'text-medium-emphasis': viewSnapshot.totalHealing === null }"
            :title="formatExact(viewSnapshot.totalHealing)"
          >
            {{ formatAmount(viewSnapshot.totalHealing) }}
          </div>
          <button
            v-if="hpsSparkline.strokes.length > 0"
            type="button"
            class="sparkline-btn"
            :title="`${t('live.trendChart')} · ${t('live.peakHps')} ${formatRate(displayPeakHps)}`"
            @click="
              trendMode = 'team';
              showTrend = !showTrend;
            "
          >
            <svg class="sparkline sparkline--healing" viewBox="0 0 120 34" aria-hidden="true">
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
                r="2.6"
                class="sparkline-dot"
              />
            </svg>
          </button>
        </div>

        <div class="kpi-strip">
          <div class="kpi-cell">
            <span class="kpi-label">{{ t('live.averageHps') }}</span>
            <span
              class="kpi-value tabular"
              :class="{ 'text-medium-emphasis': viewSnapshot.averageHps === null }"
              :title="formatExact(viewSnapshot.averageHps, '/s')"
            >
              {{ formatRate(viewSnapshot.averageHps) }}
            </span>
          </div>
          <div class="kpi-cell">
            <span class="kpi-label">{{ t('live.recentHps') }}</span>
            <span
              class="kpi-value tabular"
              :class="
                viewSnapshot.recentHps === null ? 'text-medium-emphasis' : 'kpi-value--healing'
              "
              :title="formatExact(viewSnapshot.recentHps, '/s')"
            >
              {{ formatRate(viewSnapshot.recentHps) }}
            </span>
          </div>
          <div class="kpi-cell">
            <span class="kpi-label">{{ t('live.peakHps') }}</span>
            <span
              class="kpi-value tabular"
              :class="{ 'text-medium-emphasis': displayPeakHps === null }"
              :title="formatExact(displayPeakHps, '/s')"
            >
              {{ formatRate(displayPeakHps) }}
            </span>
          </div>
        </div>

        <div v-if="healingComposition.length > 0" class="breakdown-section">
          <div class="composition-bar">
            <span
              v-for="item in healingComposition"
              :key="item.key"
              :class="['composition-segment', item.cls]"
              :style="{ width: `${item.percent}%` }"
              :title="`${item.label}: ${formatExact(item.value)} (${oneDecimalFormat.format(item.percent)}%)`"
            />
          </div>
          <div class="composition-legend">
            <button
              v-for="item in healingComposition"
              :key="item.key"
              type="button"
              class="legend-item legend-btn tabular"
              :class="{
                'legend-btn--active': expandedId === item.key,
                'legend-btn--static': item.key === '__other__',
              }"
              :title="`${item.label}: ${formatExact(item.value)} (${oneDecimalFormat.format(item.percent)}%)`"
              @click="focusHealer(item.key)"
            >
              <span :class="['legend-dot', item.cls]" />
              <span class="legend-name">{{ item.label }}</span>
              <strong class="text-healing">{{ formatAmount(item.value) }}</strong>
              <span class="legend-pct">{{ oneDecimalFormat.format(item.percent) }}%</span>
            </button>
          </div>
        </div>
      </section>
    </div>

    <!-- Collapsible 60s Interactive Trend Chart -->
    <v-expand-transition>
      <section v-if="showTrend" class="surface-card mb-3 pa-4">
        <div class="d-flex align-center justify-space-between flex-wrap ga-2 mb-3">
          <div class="d-flex align-center flex-wrap ga-2">
            <v-btn-toggle
              v-model="trendMode"
              mandatory
              density="compact"
              variant="tonal"
              color="primary"
            >
              <v-btn value="team" size="x-small">{{ t('live.trendTeam') }}</v-btn>
              <v-btn value="operators" size="x-small">{{ t('live.trendOperators') }}</v-btn>
            </v-btn-toggle>
            <span v-if="hoveredReadout" class="hover-time-pill tabular">
              {{ hoveredReadout.secondsLabel }}
            </span>
          </div>
          <div v-if="trendChart" class="d-flex align-center flex-wrap ga-3 text-caption tabular">
            <template v-if="hoveredReadout">
              <span v-for="entry in hoveredReadout.entries" :key="entry.id" class="legend-item">
                <span
                  :class="['legend-swatch', { 'legend-swatch--dashed': entry.dashed }]"
                  :style="{
                    backgroundColor: entry.dashed ? 'transparent' : entry.color,
                    borderColor: entry.color,
                  }"
                />
                <span>{{ entry.label }}</span>
                <span v-if="trendChart.dualAxis" class="axis-tag">{{
                  t(entry.axis === 'right' ? 'live.rightAxis' : 'live.leftAxis')
                }}</span>
                <strong>{{ formatRate(entry.value) }}</strong>
              </span>
            </template>
            <template v-else>
              <span v-for="s in trendChart.series" :key="s.id" class="legend-item">
                <span
                  :class="['legend-swatch', { 'legend-swatch--dashed': s.dashed }]"
                  :style="{
                    backgroundColor: s.dashed ? 'transparent' : s.color,
                    borderColor: s.color,
                  }"
                />
                <span>{{ s.label }}</span>
                <span v-if="trendChart.dualAxis" class="axis-tag">{{
                  t(s.axis === 'right' ? 'live.rightAxis' : 'live.leftAxis')
                }}</span>
                <span class="text-medium-emphasis"
                  >{{ t('live.peak') }} {{ formatRate(s.peak) }}</span
                >
              </span>
            </template>
          </div>
        </div>

        <p v-if="!trendChart" class="text-medium-emphasis">{{ t('live.trendEmpty') }}</p>
        <svg
          v-else
          class="trend-svg tabular"
          :viewBox="`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`"
          @mousemove="onChartMove"
          @mouseleave="hoveredIndex = null"
        >
          <!-- Horizontal gridlines synchronized for both Left & Right Y-axes (0%, 25%, 50%, 75%, 100%) -->
          <line
            v-for="step in 5"
            :key="`grid-${step}`"
            :x1="PLOT_LEFT"
            :x2="trendChart.plotRight"
            :y1="PLOT_TOP + ((step - 1) / 4) * PLOT_HEIGHT"
            :y2="PLOT_TOP + ((step - 1) / 4) * PLOT_HEIGHT"
            class="trend-grid"
          />

          <!-- Left Y-Axis (DPS, or HPS in HPS-only mode) -->
          <line
            :x1="PLOT_LEFT"
            :x2="PLOT_LEFT"
            :y1="PLOT_TOP"
            :y2="PLOT_BOTTOM"
            :stroke="trendChart.leftAxisColor"
            class="trend-axis-spine"
          />
          <text
            :x="PLOT_LEFT - 8"
            :y="12"
            text-anchor="end"
            :fill="trendChart.leftAxisColor"
            class="trend-axis-title"
          >
            {{ trendChart.leftAxisTitle }}
          </text>
          <text
            :x="PLOT_LEFT - 8"
            :y="PLOT_TOP + 4"
            text-anchor="end"
            :fill="trendChart.dualAxis ? trendChart.leftAxisColor : undefined"
            class="trend-axis"
          >
            {{ formatAxisRate(trendChart.leftCeiling) }}
          </text>
          <text
            :x="PLOT_LEFT - 8"
            :y="PLOT_TOP + PLOT_HEIGHT / 2 + 4"
            text-anchor="end"
            :fill="trendChart.dualAxis ? trendChart.leftAxisColor : undefined"
            class="trend-axis"
          >
            {{ formatAxisRate(trendChart.leftCeiling / 2) }}
          </text>
          <text
            :x="PLOT_LEFT - 8"
            :y="PLOT_BOTTOM + 4"
            text-anchor="end"
            :fill="trendChart.dualAxis ? trendChart.leftAxisColor : undefined"
            class="trend-axis"
          >
            0
          </text>

          <!-- Right Y-Axis (HPS in Dual-Axis mode) -->
          <g v-if="trendChart.dualAxis && trendChart.rightCeiling !== null">
            <line
              :x1="trendChart.plotRight"
              :x2="trendChart.plotRight"
              :y1="PLOT_TOP"
              :y2="PLOT_BOTTOM"
              :stroke="trendChart.rightAxisColor"
              class="trend-axis-spine"
            />
            <text
              :x="trendChart.plotRight + 8"
              :y="12"
              text-anchor="start"
              :fill="trendChart.rightAxisColor"
              class="trend-axis-title"
            >
              {{ trendChart.rightAxisTitle }}
            </text>
            <text
              :x="trendChart.plotRight + 8"
              :y="PLOT_TOP + 4"
              text-anchor="start"
              :fill="trendChart.rightAxisColor"
              class="trend-axis"
            >
              {{ formatAxisRate(trendChart.rightCeiling) }}
            </text>
            <text
              :x="trendChart.plotRight + 8"
              :y="PLOT_TOP + PLOT_HEIGHT / 2 + 4"
              text-anchor="start"
              :fill="trendChart.rightAxisColor"
              class="trend-axis"
            >
              {{ formatAxisRate(trendChart.rightCeiling / 2) }}
            </text>
            <text
              :x="trendChart.plotRight + 8"
              :y="PLOT_BOTTOM + 4"
              text-anchor="start"
              :fill="trendChart.rightAxisColor"
              class="trend-axis"
            >
              0
            </text>
          </g>

          <!-- Bottom X-Axis Time Ticks -->
          <text :x="PLOT_LEFT" :y="CHART_HEIGHT - 5" text-anchor="start" class="trend-axis">
            {{ t('live.secondsValue', { seconds: oneDecimalFormat.format(trendChart.start) }) }}
          </text>
          <text
            :x="PLOT_LEFT + trendChart.plotWidth / 2"
            :y="CHART_HEIGHT - 5"
            text-anchor="middle"
            class="trend-axis"
          >
            {{
              t('live.secondsValue', {
                seconds: oneDecimalFormat.format(trendChart.midSeconds),
              })
            }}
          </text>
          <text
            :x="trendChart.plotRight"
            :y="CHART_HEIGHT - 5"
            text-anchor="end"
            class="trend-axis"
          >
            {{ t('live.secondsValue', { seconds: oneDecimalFormat.format(trendChart.end) }) }}
          </text>

          <g v-for="s in trendChart.series" :key="`series-${s.id}`">
            <path
              v-for="(area, idx) in s.areas"
              :key="`ta-${idx}`"
              :d="area"
              :fill="s.color"
              class="trend-area"
            />
            <path
              v-for="(stroke, idx) in s.strokes"
              :key="`ts-${idx}`"
              :d="stroke"
              :stroke="s.color"
              :class="['trend-line', { 'trend-line--dashed': s.dashed }]"
            />
          </g>

          <g v-if="hoveredReadout">
            <line
              :x1="hoveredReadout.x"
              :x2="hoveredReadout.x"
              :y1="PLOT_TOP"
              :y2="PLOT_BOTTOM"
              class="trend-crosshair"
            />
            <circle
              v-for="entry in hoveredReadout.entries.filter((item) => item.y !== undefined)"
              :key="`dot-${entry.id}`"
              :cx="hoveredReadout.x"
              :cy="entry.y"
              r="3.8"
              :fill="entry.color"
              class="trend-hover-dot"
            />
          </g>
        </svg>
      </section>
    </v-expand-transition>

    <!-- Operator Telemetry Matrix Card -->
    <section class="surface-card">
      <div class="table-toolbar">
        <v-tabs v-model="metric" density="compact" color="primary">
          <v-tab value="damage">
            {{ t('live.damageTab') }}
            <span v-if="damageActiveCount > 0" class="tab-badge tabular">{{
              damageActiveCount
            }}</span>
          </v-tab>
          <v-tab value="healing">
            {{ t('live.healingTab') }}
            <span v-if="healingActiveCount > 0" class="tab-badge tabular">{{
              healingActiveCount
            }}</span>
          </v-tab>
          <v-tab value="all">
            {{ t('live.allTab') }}
            <span v-if="viewSnapshot.rows.length > 0" class="tab-badge tabular">{{
              viewSnapshot.rows.length
            }}</span>
          </v-tab>
        </v-tabs>
        <div class="d-flex align-center flex-wrap ga-2 px-3 py-1">
          <v-btn
            size="x-small"
            :prepend-icon="mdiChartTimelineVariant"
            :variant="showTrend ? 'flat' : 'tonal'"
            :color="showTrend ? 'primary' : undefined"
            :disabled="!hasTrend"
            @click="showTrend = !showTrend"
            >{{ t('live.trendChart') }}</v-btn
          >
          <v-btn
            size="x-small"
            :prepend-icon="mdiContentCopy"
            variant="tonal"
            :disabled="viewSnapshot.rows.length === 0"
            @click="copyBattleSummary"
            >{{ t('live.copySummary') }}</v-btn
          >
          <v-switch
            v-model="activeOnly"
            :label="t('live.activeOnly')"
            density="compact"
            color="primary"
            hide-details
            class="ms-2"
          />
        </div>
      </div>

      <v-divider />

      <v-alert
        v-if="
          metric === 'healing' && viewSnapshot.rows.length > 0 && viewSnapshot.totalHealing === null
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

            <!-- Damage / DPS Tab Headers (10 cols total) -->
            <template v-if="metric === 'damage'">
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'total' }"
                @click="toggleSort('total')"
              >
                <span>{{ t('live.total') }}</span>
                <v-icon
                  v-if="sortKey === 'total'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'share' }"
                @click="toggleSort('share')"
              >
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
                :class="{ 'col-active': sortKey === 'averageDps' }"
                :title="t('live.average')"
                @click="toggleSort('averageDps')"
              >
                <span>{{ t('live.averageShort') }}</span>
                <v-icon
                  v-if="sortKey === 'averageDps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'recentDps' }"
                :title="t('live.recent')"
                @click="toggleSort('recentDps')"
              >
                <span>{{ t('live.recentShort') }}</span>
                <v-icon
                  v-if="sortKey === 'recentDps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'physical' }"
                @click="toggleSort('physical')"
              >
                <span>{{ t('live.physical') }}</span>
                <v-icon
                  v-if="sortKey === 'physical'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'arts' }"
                @click="toggleSort('arts')"
              >
                <span>{{ t('live.arts') }}</span>
                <v-icon
                  v-if="sortKey === 'arts'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'trueDamage' }"
                @click="toggleSort('trueDamage')"
              >
                <span>{{ t('live.trueDamage') }}</span>
                <v-icon
                  v-if="sortKey === 'trueDamage'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'elemental' }"
                @click="toggleSort('elemental')"
              >
                <span>{{ t('live.elemental') }}</span>
                <v-icon
                  v-if="sortKey === 'elemental'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
            </template>

            <!-- Healing / HPS Tab Headers (8 cols total) -->
            <template v-else-if="metric === 'healing'">
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'healing' }"
                @click="toggleSort('healing')"
              >
                <span>{{ t('live.healing') }}</span>
                <v-icon
                  v-if="sortKey === 'healing'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'healingShare' }"
                @click="toggleSort('healingShare')"
              >
                <span>{{ t('live.share') }}</span>
                <v-icon
                  v-if="sortKey === 'healingShare'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'averageHps' }"
                :title="t('live.averageHps')"
                @click="toggleSort('averageHps')"
              >
                <span>{{ t('live.averageShort') }}</span>
                <v-icon
                  v-if="sortKey === 'averageHps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'recentHps' }"
                :title="t('live.recentHps')"
                @click="toggleSort('recentHps')"
              >
                <span>{{ t('live.recentShort') }}</span>
                <v-icon
                  v-if="sortKey === 'recentHps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'peakHps' }"
                :title="t('live.peakHps')"
                @click="toggleSort('peakHps')"
              >
                <span>{{ t('live.peak') }}</span>
                <v-icon
                  v-if="sortKey === 'peakHps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'total' }"
                @click="toggleSort('total')"
              >
                <span>{{ t('live.incidentalDamage') }}</span>
                <v-icon
                  v-if="sortKey === 'total'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
            </template>

            <!-- Combined Tab Headers (8 cols total: Damage + Healing side-by-side) -->
            <template v-else>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'total' }"
                @click="toggleSort('total')"
              >
                <span>{{ t('live.total') }}</span>
                <v-icon
                  v-if="sortKey === 'total'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'share' }"
                @click="toggleSort('share')"
              >
                <span>{{ t('live.damageShare') }}</span>
                <v-icon
                  v-if="sortKey === 'share'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'recentDps' }"
                :title="t('live.recent')"
                @click="toggleSort('recentDps')"
              >
                <span>{{ t('live.dpsShort') }}</span>
                <v-icon
                  v-if="sortKey === 'recentDps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'healing' }"
                @click="toggleSort('healing')"
              >
                <span>{{ t('live.healing') }}</span>
                <v-icon
                  v-if="sortKey === 'healing'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'healingShare' }"
                @click="toggleSort('healingShare')"
              >
                <span>{{ t('live.healingShare') }}</span>
                <v-icon
                  v-if="sortKey === 'healingShare'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
              <th
                class="sortable"
                :class="{ 'col-active': sortKey === 'recentHps' }"
                :title="t('live.recentHps')"
                @click="toggleSort('recentHps')"
              >
                <span>{{ t('live.hpsShort') }}</span>
                <v-icon
                  v-if="sortKey === 'recentHps'"
                  :icon="sortDesc ? mdiArrowDown : mdiArrowUp"
                  size="13"
                  class="ms-1"
                />
              </th>
            </template>
          </tr>
        </thead>

        <tbody>
          <template
            v-for="(
              { row, dmgShare, healShare, deployment, peakDps, peakHps }, index
            ) in displayRows"
            :key="row.id"
          >
            <tr
              class="operator-row"
              :class="{ 'operator-row--expanded': expandedId === row.id }"
              @click="toggleExpand(row.id)"
            >
              <td class="rank-col sticky-rank">
                <span :class="['rank-badge', rankBadgeClass(row, index)]">
                  {{ index + 1 }}
                </span>
              </td>
              <td
                class="operator-col sticky-operator"
                :title="deployment ? `${row.id} · ${deployment.summary}` : row.id"
              >
                <div class="operator-name-line">
                  <span class="operator-title-wrap">
                    <span v-if="deployment" class="deployed-dot" :title="deployment.summary" />
                    <span class="operator-name">{{ row.name }}</span>
                    <span
                      v-if="deployment && deployment.count > 1"
                      class="copy-badge tabular"
                      :title="deployment.summary"
                      >×{{ deployment.count }}</span
                    >
                  </span>
                  <v-icon
                    :icon="expandedId === row.id ? mdiChevronDown : mdiChevronRight"
                    size="14"
                    class="row-chevron"
                  />
                </div>
                <div class="row-bar">
                  <template v-if="metric !== 'healing'">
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
                <div
                  v-if="metric === 'all' && healingBarWidth(row) > 0"
                  class="row-bar row-bar--sub"
                >
                  <span
                    class="row-bar-segment type-healing"
                    :style="{ width: `${healingBarWidth(row)}%` }"
                  />
                </div>
              </td>

              <!-- Damage / DPS Tab Cells -->
              <template v-if="metric === 'damage'">
                <td
                  class="primary-cell"
                  :class="{ 'cell-muted': row.total === 0 }"
                  :title="formatExact(row.total)"
                >
                  {{ formatAmount(row.total) }}
                </td>
                <td :class="{ 'cell-muted': !dmgShare }" :title="formatExactShare(dmgShare)">
                  {{ formatShare(dmgShare) }}
                </td>
                <td
                  :class="{ 'cell-muted': !row.averageDps }"
                  :title="formatExact(row.averageDps, '/s')"
                >
                  {{ formatRate(row.averageDps) }}
                </td>
                <td
                  :class="{ 'cell-muted': !row.recentDps }"
                  :title="formatExact(row.recentDps, '/s')"
                >
                  {{ formatRate(row.recentDps) }}
                </td>
                <td
                  :class="row.physical > 0 ? 'text-physical' : 'cell-muted'"
                  :title="formatExact(row.physical)"
                >
                  {{ formatAmount(row.physical) }}
                </td>
                <td
                  :class="row.arts > 0 ? 'text-arts' : 'cell-muted'"
                  :title="formatExact(row.arts)"
                >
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

              <!-- Healing / HPS Tab Cells -->
              <template v-else-if="metric === 'healing'">
                <td
                  class="primary-cell"
                  :class="row.healing && row.healing > 0 ? 'text-healing' : 'cell-muted'"
                  :title="formatExact(row.healing)"
                >
                  {{ formatAmount(row.healing) }}
                </td>
                <td :class="{ 'cell-muted': !healShare }" :title="formatExactShare(healShare)">
                  {{ formatShare(healShare) }}
                </td>
                <td
                  :class="{ 'cell-muted': !row.averageHps }"
                  :title="formatExact(row.averageHps, '/s')"
                >
                  {{ formatRate(row.averageHps) }}
                </td>
                <td
                  :class="{ 'cell-muted': !row.recentHps }"
                  :title="formatExact(row.recentHps, '/s')"
                >
                  {{ formatRate(row.recentHps) }}
                </td>
                <td :class="{ 'cell-muted': !peakHps }" :title="formatExact(peakHps, '/s')">
                  {{ formatRate(peakHps) }}
                </td>
                <td :class="{ 'cell-muted': row.total === 0 }" :title="formatExact(row.total)">
                  {{ formatAmount(row.total) }}
                </td>
              </template>

              <!-- Combined Tab Cells -->
              <template v-else>
                <td
                  class="primary-cell"
                  :class="{ 'cell-muted': row.total === 0 }"
                  :title="formatExact(row.total)"
                >
                  {{ formatAmount(row.total) }}
                </td>
                <td :class="{ 'cell-muted': !dmgShare }" :title="formatExactShare(dmgShare)">
                  {{ formatShare(dmgShare) }}
                </td>
                <td
                  :class="{ 'cell-muted': !row.recentDps }"
                  :title="formatExact(row.recentDps, '/s')"
                >
                  {{ formatRate(row.recentDps) }}
                </td>
                <td
                  class="primary-cell"
                  :class="row.healing && row.healing > 0 ? 'text-healing' : 'cell-muted'"
                  :title="formatExact(row.healing)"
                >
                  {{ formatAmount(row.healing) }}
                </td>
                <td :class="{ 'cell-muted': !healShare }" :title="formatExactShare(healShare)">
                  {{ formatShare(healShare) }}
                </td>
                <td
                  :class="{ 'cell-muted': !row.recentHps }"
                  :title="formatExact(row.recentHps, '/s')"
                >
                  {{ formatRate(row.recentHps) }}
                </td>
              </template>
            </tr>

            <!-- Structured 3-Column Operator Telemetry Inspector -->
            <tr v-if="expandedId === row.id" class="detail-row">
              <td :colspan="tableColumnCount" class="detail-cell">
                <div class="inspector-grid" :class="{ 'inspector-grid--two': !expandedSparklines }">
                  <!-- Col 1: Damage Breakdown -->
                  <div class="inspector-block">
                    <div class="inspector-head">
                      <span class="detail-tag detail-tag--damage">{{
                        t('live.operatorDamage')
                      }}</span>
                      <strong class="tabular">{{ formatAmount(row.total) }}</strong>
                      <span class="text-medium-emphasis tabular">{{ formatShare(dmgShare) }}</span>
                    </div>
                    <div class="inspector-rates tabular">
                      <span>{{ t('live.averageShort') }} {{ formatRate(row.averageDps) }}</span>
                      <span>{{ t('live.recentShort') }} {{ formatRate(row.recentDps) }}</span>
                      <span>{{ t('live.peak') }} {{ formatRate(peakDps) }}</span>
                    </div>
                    <div v-if="operatorDamageBreakdown(row).length > 0" class="mini-bars">
                      <div
                        v-for="part in operatorDamageBreakdown(row)"
                        :key="part.key"
                        class="mini-bar-row tabular"
                      >
                        <span class="mini-bar-label">
                          <span :class="['legend-dot', part.cls]" />
                          {{ part.label }}
                        </span>
                        <span class="mini-bar-track">
                          <span
                            :class="['mini-bar-fill', part.cls]"
                            :style="{ width: `${part.percent}%` }"
                          />
                        </span>
                        <strong :class="['mini-bar-val', part.textCls]">{{
                          formatAmount(part.value)
                        }}</strong>
                        <span class="mini-bar-pct"
                          >{{ oneDecimalFormat.format(part.percent) }}%</span
                        >
                      </div>
                    </div>
                  </div>

                  <!-- Col 2: Healing & Deployment Info -->
                  <div class="inspector-block">
                    <div class="inspector-head">
                      <span class="detail-tag detail-tag--healing">{{
                        t('live.operatorHealing')
                      }}</span>
                      <strong class="tabular text-healing">{{ formatAmount(row.healing) }}</strong>
                      <span class="text-medium-emphasis tabular">{{ formatShare(healShare) }}</span>
                    </div>
                    <div class="inspector-rates tabular">
                      <span>{{ t('live.averageShort') }} {{ formatRate(row.averageHps) }}</span>
                      <span>{{ t('live.recentShort') }} {{ formatRate(row.recentHps) }}</span>
                      <span>{{ t('live.peak') }} {{ formatRate(peakHps) }}</span>
                    </div>
                    <div class="inspector-meta">
                      <template v-if="deployment">
                        <span
                          v-for="item in deployment.tiles"
                          :key="item.key"
                          class="meta-pill meta-pill--board tabular"
                        >
                          <span class="deployed-dot" />
                          {{ item.tile }} · {{ item.elevation }}
                        </span>
                        <span
                          v-if="deployment.count > 1"
                          class="meta-pill meta-pill--copies tabular"
                        >
                          {{ t('live.combinedCopies', { count: deployment.count }) }}
                        </span>
                      </template>
                      <span class="meta-pill detail-id"
                        >{{ t('live.codename') }}: {{ row.id }}</span
                      >
                    </div>
                  </div>

                  <!-- Col 3: Personal Recent 60s Shared-Scale Waveform -->
                  <div v-if="expandedSparklines" class="inspector-block inspector-block--spark">
                    <div class="d-flex align-center justify-space-between ga-2 text-caption mb-1">
                      <span class="text-medium-emphasis"
                        >{{ t('live.trendChart') }} · {{ t('live.peak') }}</span
                      >
                      <span class="d-flex align-center ga-2 tabular">
                        <span v-if="expandedSparklines.dps" class="spark-peak spark-peak--damage">
                          DPS {{ formatRate(expandedSparklines.dps.peak) }}
                        </span>
                        <span v-if="expandedSparklines.hps" class="spark-peak spark-peak--healing">
                          HPS {{ formatRate(expandedSparklines.hps.peak) }}
                        </span>
                      </span>
                    </div>
                    <svg class="detail-spark-svg" viewBox="0 0 220 50" aria-hidden="true">
                      <g v-if="expandedSparklines.dps" class="sparkline--damage">
                        <path
                          v-for="(area, idx) in expandedSparklines.dps.areas"
                          :key="`oda-${idx}`"
                          :d="area"
                          class="sparkline-area"
                        />
                        <path
                          v-for="(stroke, idx) in expandedSparklines.dps.strokes"
                          :key="`ods-${idx}`"
                          :d="stroke"
                          class="sparkline-stroke"
                        />
                        <circle
                          v-if="expandedSparklines.dps.dot"
                          :cx="expandedSparklines.dps.dot.x"
                          :cy="expandedSparklines.dps.dot.y"
                          r="2.4"
                          class="sparkline-dot"
                        />
                      </g>
                      <g v-if="expandedSparklines.hps" class="sparkline--healing">
                        <path
                          v-for="(area, idx) in expandedSparklines.hps.areas"
                          :key="`oha-${idx}`"
                          :d="area"
                          class="sparkline-area"
                        />
                        <path
                          v-for="(stroke, idx) in expandedSparklines.hps.strokes"
                          :key="`ohs-${idx}`"
                          :d="stroke"
                          :class="[
                            'sparkline-stroke',
                            { 'sparkline-stroke--dashed': expandedSparklines.both },
                          ]"
                        />
                        <circle
                          v-if="expandedSparklines.hps.dot"
                          :cx="expandedSparklines.hps.dot.x"
                          :cy="expandedSparklines.hps.dot.y"
                          r="2.4"
                          class="sparkline-dot"
                        />
                      </g>
                    </svg>
                  </div>
                </div>
              </td>
            </tr>
          </template>

          <tr v-if="rows.length === 0">
            <td
              :colspan="tableColumnCount"
              class="empty-cell text-center text-medium-emphasis py-10"
            >
              {{ viewSnapshot.rows.length === 0 ? t('live.empty') : t('live.emptyFiltered') }}
            </td>
          </tr>
        </tbody>
      </v-table>

      <v-divider />
      <div class="table-footer text-caption text-medium-emphasis">
        {{ t('live.note') }}
      </div>
    </section>

    <v-snackbar v-model="summarySnackbar" timeout="2200">{{ summaryNotice }}</v-snackbar>
  </div>
</template>

<style scoped>
.live-page {
  --color-physical: #d84315;
  --color-arts: #0277bd;
  --color-true: #7b1fa2;
  --color-elemental: #c2185b;
  --color-healing: #1b7f4b;
  --color-healing-2: #00897b;
  --color-healing-3: #43a047;
  --color-healing-4: #80cbc4;
  --text-physical: #bf360c;
  --text-arts: #01579b;
  --text-true: #6a1b9a;
  --text-elemental: #ad1457;
  --text-healing: #146c3e;
  --card-border: rgba(var(--v-theme-outline-variant), 0.72);
  --card-shadow: 0 1px 3px rgba(15, 23, 42, 0.05), 0 4px 12px rgba(15, 23, 42, 0.03);
  --rank-gold-bg: rgba(217, 119, 6, 0.14);
  --rank-gold-fg: #b45309;
  --rank-silver-bg: rgba(100, 116, 139, 0.14);
  --rank-silver-fg: #475569;
  --rank-bronze-bg: rgba(180, 83, 9, 0.12);
  --rank-bronze-fg: #9a3412;
  --board-accent: #0d9488;
}

.live-page--dark {
  --color-physical: #ffb74d;
  --color-arts: #4fc3f7;
  --color-true: #ce93d8;
  --color-elemental: #f06292;
  --color-healing: #4ade80;
  --color-healing-2: #2dd4bf;
  --color-healing-3: #86efac;
  --color-healing-4: #99f6e4;
  --text-physical: #ffcc80;
  --text-arts: #81d4fa;
  --text-true: #e1bee7;
  --text-elemental: #f48fb1;
  --text-healing: #6ee7b7;
  --card-border: rgba(255, 255, 255, 0.09);
  --card-shadow: 0 2px 10px rgba(0, 0, 0, 0.24);
  --rank-gold-bg: rgba(251, 191, 36, 0.18);
  --rank-gold-fg: #fcd34d;
  --rank-silver-bg: rgba(148, 163, 184, 0.18);
  --rank-silver-fg: #e2e8f0;
  --rank-bronze-bg: rgba(251, 146, 60, 0.16);
  --rank-bronze-fg: #fdba74;
  --board-accent: #2dd4bf;
}

.tabular,
.live-table {
  font-variant-numeric: tabular-nums;
}

.session-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 10px;
}

.ga-1-5 {
  gap: 6px;
}

.round-pill {
  text-transform: none;
  letter-spacing: 0;
  padding-inline: 10px !important;
}

.session-action {
  padding-inline: 10px !important;
}

.phase-dot {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  flex: 0 0 auto;
}

.phase-dot--live {
  background: #16a34a;
  box-shadow: 0 0 0 3px rgba(22, 163, 74, 0.22);
  animation: pulse-live 2s ease-in-out infinite;
}

.live-page--dark .phase-dot--live {
  background: #4ade80;
  box-shadow: 0 0 0 3px rgba(74, 222, 128, 0.28);
}

.phase-dot--history {
  background: #d97706;
  box-shadow: 0 0 0 3px rgba(217, 119, 6, 0.2);
}

.phase-dot--warn {
  background: #f57c00;
}

.phase-dot--error {
  background: #d32f2f;
}

.phase-dot--sync {
  background: rgb(var(--v-theme-primary));
}

.phase-dot--idle {
  background: rgba(var(--v-theme-on-surface), 0.35);
}

@keyframes pulse-live {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.45;
  }
}

/* Standalone Elevated Telemetry Cards */
.telemetry-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 14px;
}

.telemetry-card {
  position: relative;
  border-radius: 14px;
  padding: 14px 16px;
  background: rgb(var(--v-theme-surface));
  border: 1px solid var(--card-border);
  box-shadow: var(--card-shadow);
  overflow: hidden;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.telemetry-card::before {
  content: '';
  position: absolute;
  inset: 0 0 auto 0;
  height: 3px;
}

.telemetry-card--damage::before {
  background: linear-gradient(
    90deg,
    rgb(var(--v-theme-primary)),
    rgba(var(--v-theme-primary), 0.22)
  );
}

.telemetry-card--healing::before {
  background: linear-gradient(90deg, var(--color-healing), rgba(45, 212, 191, 0.25));
}

.telemetry-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.telemetry-title {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 0.84rem;
  font-weight: 600;
}

.telemetry-title--damage {
  color: rgb(var(--v-theme-primary));
}

.telemetry-title--healing {
  color: var(--text-healing);
}

.title-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border-radius: 7px;
}

.title-badge--damage {
  background: rgba(var(--v-theme-primary), 0.12);
  color: rgb(var(--v-theme-primary));
}

.title-badge--healing {
  background: rgba(27, 127, 75, 0.12);
  color: var(--color-healing);
}

.live-page--dark .title-badge--healing {
  background: rgba(74, 222, 128, 0.14);
}

.count-pill {
  font-size: 0.72rem;
  font-weight: 500;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgb(var(--v-theme-surface-container));
  color: rgba(var(--v-theme-on-surface), 0.72);
}

.hero-row {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 12px;
}

.hero-value {
  font-size: 1.9rem;
  font-weight: 700;
  line-height: 1.1;
  letter-spacing: -0.025em;
}

.sparkline-btn {
  padding: 3px 4px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  cursor: pointer;
  line-height: 0;
  transition: background-color 140ms ease;
}

.sparkline-btn:hover {
  background: rgba(var(--v-theme-on-surface), 0.06);
}

.sparkline {
  width: 120px;
  height: 34px;
  display: block;
  overflow: visible;
}

.sparkline-stroke {
  fill: none;
  stroke-width: 1.9;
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

/* Structured 3-column KPI Strip */
.kpi-strip {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  border-radius: 10px;
  background: rgb(var(--v-theme-surface-container-low));
  border: 1px solid rgba(var(--v-theme-outline-variant), 0.45);
  padding: 8px 0;
}

.kpi-cell {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding-inline: 10px;
}

.kpi-cell + .kpi-cell {
  border-inline-start: 1px solid rgba(var(--v-theme-outline-variant), 0.55);
}

.kpi-label {
  font-size: 0.69rem;
  color: rgba(var(--v-theme-on-surface), 0.62);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.kpi-value {
  font-size: 0.92rem;
  font-weight: 600;
  line-height: 1.25;
}

.kpi-value--emphasis {
  color: rgb(var(--v-theme-primary));
}

.kpi-value--healing {
  color: var(--text-healing);
}

.breakdown-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: auto;
}

.composition-bar {
  display: flex;
  height: 7px;
  border-radius: 999px;
  overflow: hidden;
  background: rgba(var(--v-theme-on-surface), 0.08);
  gap: 1.5px;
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
  gap: 2px 4px;
  font-size: 0.7rem;
  line-height: 1.3;
  color: rgba(var(--v-theme-on-surface), 0.76);
}

.legend-item {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  white-space: nowrap;
}

.legend-pct {
  color: rgba(var(--v-theme-on-surface), 0.56);
}

.legend-btn {
  border: 0;
  border-radius: 6px;
  padding: 2px 6px;
  margin-inline: -3px;
  background: transparent;
  color: inherit;
  font: inherit;
  cursor: pointer;
  transition:
    background-color 140ms ease,
    color 140ms ease;
}

.legend-btn:hover {
  background: rgba(var(--v-theme-on-surface), 0.07);
  color: rgb(var(--v-theme-on-surface));
}

.legend-btn--active {
  background: rgba(var(--v-theme-primary), 0.14);
  color: rgb(var(--v-theme-on-surface));
  font-weight: 600;
}

.legend-btn--static {
  cursor: default;
}

.legend-btn--static:hover {
  background: transparent;
}

.legend-name {
  max-width: 72px;
  overflow: hidden;
  text-overflow: ellipsis;
}

.legend-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex: 0 0 auto;
}

/* Unified Surface Card for Trend Chart & Table */
.surface-card {
  border-radius: 14px;
  background: rgb(var(--v-theme-surface));
  border: 1px solid var(--card-border);
  box-shadow: var(--card-shadow);
  overflow: hidden;
}

.hover-time-pill {
  font-size: 0.73rem;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgba(var(--v-theme-primary), 0.12);
  color: rgb(var(--v-theme-primary));
}

.trend-svg {
  width: 100%;
  height: 172px;
  display: block;
  cursor: crosshair;
}

.trend-grid {
  stroke: rgba(var(--v-theme-on-surface), 0.1);
  stroke-width: 1;
  stroke-dasharray: 2 3;
}

.trend-axis-spine {
  stroke-width: 1;
  opacity: 0.36;
}

.trend-axis-title {
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.04em;
}

.trend-axis {
  fill: rgba(var(--v-theme-on-surface), 0.58);
  font-size: 10.5px;
}

.trend-line {
  fill: none;
  stroke-width: 2.1;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.trend-line--dashed {
  stroke-dasharray: 5 3.5;
}

.legend-swatch {
  width: 10px;
  height: 3px;
  border-radius: 999px;
  flex: 0 0 auto;
}

.legend-swatch--dashed {
  height: 0;
  border-top: 2px dashed;
  border-radius: 0;
}

.axis-tag {
  font-size: 0.66rem;
  padding: 0 4px;
  border-radius: 4px;
  background: rgba(var(--v-theme-on-surface), 0.07);
  color: rgba(var(--v-theme-on-surface), 0.62);
}

.trend-area {
  opacity: 0.13;
}

.trend-crosshair {
  stroke: rgba(var(--v-theme-on-surface), 0.35);
  stroke-width: 1;
  stroke-dasharray: 3 3;
}

.trend-hover-dot {
  stroke: rgb(var(--v-theme-surface));
  stroke-width: 1.8;
}

/* Table Toolbar & Matrix */
.table-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 4px 8px;
  background: rgb(var(--v-theme-surface-container-low));
}

.tab-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 18px;
  height: 18px;
  padding-inline: 5px;
  margin-inline-start: 6px;
  border-radius: 999px;
  font-size: 0.68rem;
  font-weight: 600;
  background: rgba(var(--v-theme-on-surface), 0.09);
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

.text-healing {
  color: var(--text-healing);
}

.live-table thead th {
  font-size: 0.74rem;
  font-weight: 600;
  color: rgba(var(--v-theme-on-surface), 0.72);
  background: rgb(var(--v-theme-surface-container-low)) !important;
}

.live-table th,
.live-table td {
  white-space: nowrap;
  padding-inline: 9px !important;
}

.live-table tbody tr.operator-row {
  cursor: pointer;
}

.live-table tbody tr.operator-row td {
  padding-block: 7px !important;
}

.live-table tbody tr.operator-row--expanded td {
  background: color-mix(
    in srgb,
    rgb(var(--v-theme-primary)) 6%,
    rgb(var(--v-theme-surface))
  ) !important;
}

.live-table th.sortable {
  cursor: pointer;
  user-select: none;
}

.live-table th.sortable:hover,
.live-table th.col-active {
  color: rgb(var(--v-theme-primary));
}

.live-table td:not(.rank-col):not(.operator-col):not(.detail-cell):not(.empty-cell),
.live-table th:not(.rank-col):not(.operator-col) {
  text-align: right;
}

.empty-cell {
  text-align: center !important;
  white-space: normal !important;
}

.rank-col {
  width: 38px;
  min-width: 38px;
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
  left: 38px;
}

.rank-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 22px;
  height: 22px;
  border-radius: 6px;
  font-size: 0.72rem;
  font-weight: 700;
  color: rgba(var(--v-theme-on-surface), 0.56);
}

.rank-badge--top-1 {
  background: var(--rank-gold-bg);
  color: var(--rank-gold-fg);
}

.rank-badge--top-2 {
  background: var(--rank-silver-bg);
  color: var(--rank-silver-fg);
}

.rank-badge--top-3 {
  background: var(--rank-bronze-bg);
  color: var(--rank-bronze-fg);
}

.operator-col {
  min-width: 122px;
}

.operator-name-line {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}

.operator-title-wrap {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}

.deployed-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--board-accent);
  flex: 0 0 auto;
}

.operator-name {
  font-weight: 600;
  line-height: 1.25;
}

.copy-badge {
  display: inline-flex;
  align-items: center;
  padding: 0 5px;
  height: 16px;
  border-radius: 4px;
  font-size: 0.67rem;
  font-weight: 700;
  background: var(--rank-gold-bg);
  color: var(--rank-gold-fg);
}

.row-chevron {
  opacity: 0.25;
  transition: opacity 140ms ease;
}

.operator-row:hover .row-chevron,
.operator-row--expanded .row-chevron {
  opacity: 0.85;
}

.row-bar {
  display: flex;
  height: 5px;
  margin-top: 4px;
  border-radius: 999px;
  overflow: hidden;
  background: rgba(var(--v-theme-on-surface), 0.08);
}

.row-bar--sub {
  height: 3px;
  margin-top: 2px;
}

.primary-cell {
  font-weight: 600;
}

.cell-muted {
  color: rgba(var(--v-theme-on-surface), 0.36);
}

/* Structured 3-Column Operator Inspector */
.detail-row:hover {
  background: transparent !important;
}

.detail-cell {
  white-space: normal !important;
  padding: 6px 14px 12px 46px !important;
  background: rgb(var(--v-theme-surface-container-low));
}

.inspector-grid {
  display: grid;
  grid-template-columns: minmax(210px, 1.25fr) minmax(195px, 1fr) minmax(204px, 0.9fr);
  gap: 12px;
  padding: 12px 14px;
  border-radius: 12px;
  border: 1px solid var(--card-border);
  background: rgb(var(--v-theme-surface));
}

.inspector-grid--two {
  grid-template-columns: minmax(210px, 1.25fr) minmax(195px, 1fr);
}

.inspector-block {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 0.78rem;
  min-width: 0;
}

.inspector-block + .inspector-block {
  padding-inline-start: 12px;
  border-inline-start: 1px solid rgba(var(--v-theme-outline-variant), 0.45);
}

.inspector-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}

.inspector-rates {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 10px;
  font-size: 0.72rem;
  color: rgba(var(--v-theme-on-surface), 0.68);
}

.mini-bars {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin-top: 2px;
}

.mini-bar-row {
  display: grid;
  grid-template-columns: 48px minmax(44px, 1fr) auto auto;
  align-items: center;
  gap: 6px;
  font-size: 0.72rem;
}

.mini-bar-label {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: rgba(var(--v-theme-on-surface), 0.76);
}

.mini-bar-track {
  height: 5px;
  border-radius: 999px;
  overflow: hidden;
  background: rgba(var(--v-theme-on-surface), 0.08);
}

.mini-bar-fill {
  display: block;
  height: 100%;
  border-radius: 999px;
}

.mini-bar-val {
  text-align: right;
  font-weight: 600;
}

.mini-bar-pct {
  min-width: 36px;
  text-align: right;
  color: rgba(var(--v-theme-on-surface), 0.56);
}

.inspector-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 4px;
}

.meta-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.7rem;
  padding: 2px 7px;
  border-radius: 6px;
  background: rgb(var(--v-theme-surface-container));
  color: rgba(var(--v-theme-on-surface), 0.74);
}

.meta-pill--board {
  background: rgba(13, 148, 136, 0.12);
  color: var(--board-accent);
  font-weight: 500;
}

.meta-pill--copies {
  background: var(--rank-gold-bg);
  color: var(--rank-gold-fg);
  font-weight: 600;
}

.detail-tag {
  font-size: 0.69rem;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 5px;
}

.detail-tag--damage {
  background: rgba(var(--v-theme-primary), 0.14);
  color: rgb(var(--v-theme-primary));
}

.detail-tag--healing {
  background: rgba(27, 127, 75, 0.14);
  color: var(--text-healing);
}

.live-page--dark .detail-tag--healing {
  background: rgba(74, 222, 128, 0.16);
}

.detail-id {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
}

.spark-peak {
  font-size: 0.7rem;
  font-weight: 600;
}

.spark-peak--damage {
  color: rgb(var(--v-theme-primary));
}

.spark-peak--healing {
  color: var(--text-healing);
}

.sparkline-stroke--dashed {
  stroke-dasharray: 4 3;
}

.detail-spark-svg {
  width: 220px;
  max-width: 100%;
  height: auto;
  aspect-ratio: 220 / 50;
  display: block;
  overflow: visible;
}

.table-footer {
  padding: 10px 16px;
  background: rgb(var(--v-theme-surface-container-low));
}

@media (max-width: 780px) {
  .inspector-grid {
    grid-template-columns: minmax(0, 1fr);
  }
  .inspector-block + .inspector-block {
    padding-inline-start: 0;
    padding-top: 8px;
    border-inline-start: 0;
    border-top: 1px solid rgba(var(--v-theme-outline-variant), 0.45);
  }
}

@media (max-width: 680px) {
  .telemetry-grid {
    grid-template-columns: minmax(0, 1fr);
  }
  .hero-value {
    font-size: 1.55rem;
  }
}
</style>
