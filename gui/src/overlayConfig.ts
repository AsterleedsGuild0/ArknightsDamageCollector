/** Display defaults mirror the standalone overlay's configuration. The file may contain any subset. */
export const curveMetrics = ['dps', 'hps', 'damage'] as const;
export const curveSeries = ['operators', 'total'] as const;
export const statFields = ['damage', 'dps', 'hps', 'share'] as const;
export type StatFields = Record<(typeof statFields)[number], boolean>;
export interface CurveStyle {
  lineWidth: number;
  smooth: boolean;
  dashed: boolean;
  palette: string[];
}

export interface TextStyle {
  font: string;
  size: number;
  bold: boolean;
  color: string;
}

function style(size: number, bold: boolean, color: string): TextStyle {
  return { font: '', size, bold, color };
}

const common = { enabled: true, scale: 1, opacity: 1, background: '#101418C8' };
// The native layout protocol carries numeric fields only. Keep the wire IDs stable.
export const dockModes = { inside: 0, left: 1, right: 2, auto: 3 } as const;
// Until the first outside drag, anchor at the saved inside height.
const positioned = { ...common, dock: Number(dockModes.inside), dockY: -1 };

export const overlayDefaults = {
  keepSeconds: 0,
  sampleHz: 20,
  cameraHz: 60,
  refreshHz: 25,
  recordCaptures: false,
  widgets: {
    meter: {
      ...positioned,
      x: 0.01,
      y: 0.2,
      title: style(15, true, '#00E676'),
      name: style(16, false, '#ECEEF0'),
      value: style(16, false, '#ECEEF0'),
      barColor: '#26486E',
      maxRows: 12,
      columns: { damage: true, dps: true, hps: false, share: true },
    },
    status: { ...positioned, x: 0.01, y: 0.16, text: style(13, false, '#A0A6AC') },
    curve: {
      ...positioned,
      enabled: false,
      x: 0.7,
      y: 0.05,
      title: style(14, true, '#00E676'),
      axis: style(11, false, '#A0A6AC'),
      metric: 'dps' as (typeof curveMetrics)[number],
      dualAxis: false,
      swapAxes: false,
      series: 'operators' as (typeof curveSeries)[number],
      windowSeconds: 60,
      width: 360,
      height: 160,
      // Keep the original fields for DPS and cumulative damage.
      lineWidth: 2,
      smooth: true,
      dashed: false,
      hps: {
        lineWidth: 2,
        smooth: true,
        dashed: true,
        palette: [
          '#4ADE80',
          '#A3E635',
          '#2DD4BF',
          '#FACC15',
          '#22C55E',
          '#67E8F9',
          '#FB7185',
          '#C084FC',
        ],
      },
      palette: [
        '#F24891',
        '#50C5B7',
        '#49CFF5',
        '#FF8040',
        '#FFA74F',
        '#9534EB',
        '#7CB342',
        '#FFD54F',
      ],
    },
    heads: {
      ...common,
      enabled: false,
      background: '#101418A0',
      text: style(13, true, '#ECEEF0'),
      offsetY: 0,
      fields: { damage: true, dps: true, hps: false, share: false },
    },
  },
};

export type OverlayConfig = typeof overlayDefaults;
type WidgetId = keyof OverlayConfig['widgets'];
export type PositionedId = Exclude<WidgetId, 'heads'>;
export const positionedIds = (Object.keys(overlayDefaults.widgets) as WidgetId[]).filter(
  (id) => id !== 'heads',
);
export const layoutKeys = ['x', 'y', 'scale', 'dock', 'dockY'] as const;
export type Layout = Partial<
  Record<PositionedId, Partial<Record<(typeof layoutKeys)[number], number>>>
>;

export function widgetLayout(widget: OverlayConfig['widgets'][PositionedId]) {
  const { x, y, scale, dock, dockY } = widget;
  return { x, y, scale, dock, dockY };
}

const hzRange = { min: 1, max: 100, step: 1 };
/** Bounds shared by settings normalization and the slider controls. */
export const ranges = {
  sampleHz: hzRange,
  cameraHz: hzRange,
  refreshHz: hzRange,
  scale: { min: 0.25, max: 4, step: 0.05 },
  opacity: { min: 0.1, max: 1, step: 0.05 },
  size: { min: 8, max: 72, step: 1 },
  maxRows: { min: 1, max: 32, step: 1 },
  windowSeconds: { min: 10, max: 600, step: 1 },
  width: { min: 120, max: 1200, step: 1 },
  height: { min: 60, max: 800, step: 1 },
  lineWidth: { min: 1, max: 6, step: 1 },
  offsetY: { min: -300, max: 300, step: 1 },
};

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function display(defaultValue: unknown, input: unknown, key: string): unknown {
  if (Array.isArray(defaultValue)) {
    const slots: unknown[] = Array.isArray(input) ? input : [];
    return defaultValue.map((color: unknown, index: number) => display(color, slots[index], key));
  }
  if (isObject(defaultValue)) {
    const fields = isObject(input) ? input : {};
    return Object.fromEntries(
      Object.entries(defaultValue).map(([field, fallback]) => [
        field,
        display(fallback, fields[field], field),
      ]),
    );
  }
  if (typeof defaultValue !== typeof input) return defaultValue;
  if (typeof input === 'number') {
    if (!Number.isFinite(input)) return defaultValue;
    if (key === 'dock')
      return Object.values(dockModes).some((id) => id === input) ? input : defaultValue;
    if (key === 'dockY') return input >= 0 && input <= 1 ? input : defaultValue;
    if (Object.hasOwn(ranges, key)) {
      const { min, max, step } = ranges[key as keyof typeof ranges];
      return Math.min(max, Math.max(min, step === 1 ? Math.round(input) : input));
    }
    return key === 'keepSeconds'
      ? Math.min(3600, Math.max(0, Math.round(input)))
      : Math.min(1, Math.max(0, input));
  }
  if (
    typeof defaultValue === 'string' &&
    defaultValue.startsWith('#') &&
    (typeof input !== 'string' || !/^#[\da-f]{6}([\da-f]{2})?$/i.test(input))
  )
    return defaultValue;
  return input;
}

/** A new, complete display model, without sharing nested fields with the defaults or the input. */
export function fillOverlay(raw: Record<string, unknown>): OverlayConfig {
  const config = display(overlayDefaults, raw, '') as OverlayConfig;
  const curve = config.widgets.curve;
  if (!curveMetrics.includes(curve.metric)) curve.metric = overlayDefaults.widgets.curve.metric;
  if (!curveSeries.includes(curve.series)) curve.series = overlayDefaults.widgets.curve.series;
  const input = isObject(raw.widgets) ? raw.widgets.curve : undefined;
  if (isObject(input) && !Object.hasOwn(input, 'hps')) {
    // Older profiles shared width and smoothing. The old palette also
    // controlled healing when the chart was set to HPS alone.
    curve.hps.lineWidth = curve.lineWidth;
    curve.hps.smooth = curve.smooth;
    if (!curve.dualAxis && curve.metric === 'hps' && Array.isArray(input.palette)) {
      curve.hps.palette = display(
        overlayDefaults.widgets.curve.hps.palette,
        input.palette,
        'palette',
      ) as string[];
    }
  }
  return config;
}
