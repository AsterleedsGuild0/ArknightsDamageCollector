<script setup lang="ts">
import {
  mdiChartBar,
  mdiChartLine,
  mdiChevronDown,
  mdiChevronUp,
  mdiClockOutline,
  mdiRestore,
  mdiTagOutline,
} from '@mdi/js';
import { computed, ref } from 'vue';
import { useRetention } from '../liveControls';
import { useI18n } from 'vue-i18n';
import {
  curveMetrics,
  curveSeries,
  dockModes,
  overlayDefaults,
  widgetLayout,
  type CurveStyle,
  type OverlayConfig,
  type PositionedId,
  type StatFields as StatFieldsMap,
} from '../overlayConfig';
import { useSettingsStore } from '../stores/settings';
import { useLiveStore } from '../stores/live';
import ColorField from './ColorField.vue';
import StatFields from './StatFields.vue';
import TextStyleFields from './TextStyleFields.vue';
import WidgetSlider from './WidgetSlider.vue';

type OverlayPreset = 'dps' | 'hps' | 'both';
type CurveMetricChoice = (typeof curveMetrics)[number] | 'dual';

const { t } = useI18n();
const settings = useSettingsStore();
const live = useLiveStore();
const config = computed(() => settings.draft?.overlay);
const keepUntilNext = useRetention(config);

type WidgetId = keyof OverlayConfig['widgets'];
const icons = {
  meter: mdiChartBar,
  status: mdiClockOutline,
  curve: mdiChartLine,
  heads: mdiTagOutline,
};
const selected = ref<WidgetId>('meter');
const widget = computed(() => config.value?.widgets[selected.value]);
const advanced = ref(false);

function selectWidget(id: WidgetId) {
  if (selected.value !== id) advanced.value = false;
  selected.value = id;
}

const metrics = computed((): { value: CurveMetricChoice; title: string }[] => {
  const base: { value: CurveMetricChoice; title: string }[] = curveMetrics.map((value) => ({
    value,
    title: t(`widgets.stats.${value}`),
  }));
  if (!live.nativeStats) return base;
  return [base[0], base[1], { value: 'dual', title: t('live.curveDualAxis') }, base[2]];
});
const series = computed(() =>
  curveSeries.map((value) => ({ value, title: t(`widgets.seriesChoices.${value}`) })),
);
const dockChoices = computed(() =>
  Object.entries(dockModes).map(([key, value]) => ({
    value,
    title: t(`widgets.dockChoices.${key}`),
  })),
);
const presets: { value: OverlayPreset; title: string }[] = [
  { value: 'dps', title: 'live.overlayPresetDps' },
  { value: 'hps', title: 'live.overlayPresetHps' },
  { value: 'both', title: 'live.overlayPresetBoth' },
];
const plotFields = ['windowSeconds', 'width', 'height'] as const;
const editingRate = ref<'dps' | 'hps'>('dps');
const styles = computed(() => {
  const curve = config.value?.widgets.curve;
  return curve && { dps: curve, hps: curve.hps };
});
const lineStyle = computed<CurveStyle | undefined>(() => styles.value?.[editingRate.value]);

function currentPreset(fields: StatFieldsMap): OverlayPreset | null {
  const hasDamage = fields.damage || fields.dps;
  if (hasDamage && fields.hps) return 'both';
  if (fields.hps && !hasDamage) return 'hps';
  if (hasDamage) return 'dps';
  return null;
}

function applyPreset(fields: StatFieldsMap, preset: OverlayPreset, heads: boolean): StatFieldsMap {
  const share = heads ? fields.share : true;
  if (preset === 'hps') return { damage: false, dps: false, hps: true, share };
  if (preset === 'both') return { damage: true, dps: true, hps: true, share };
  return { damage: true, dps: true, hps: false, share };
}

function curveMetricValue(widget: {
  metric: (typeof curveMetrics)[number];
  dualAxis: boolean;
}): CurveMetricChoice {
  return live.nativeStats && widget.dualAxis ? 'dual' : widget.metric;
}

function setCurveMetric(choice: CurveMetricChoice | null) {
  if (!config.value || !choice) return;
  const widget = config.value.widgets.curve;
  if (choice === 'dual') {
    widget.metric = 'dps';
    widget.dualAxis = true;
  } else {
    widget.metric = choice;
    widget.dualAxis = false;
  }
}

function resetPosition(id: PositionedId) {
  if (config.value)
    Object.assign(config.value.widgets[id], widgetLayout(overlayDefaults.widgets[id]));
}

function widgetSummary(item: OverlayConfig['widgets'][WidgetId]) {
  if (!('dock' in item)) {
    if (live.isMacos) return t('widgets.headsUnsupported');
    if (live.nativeStats && item.enabled && live.snapshot.phase === 'live' && !live.snapshot.board)
      return t('widgets.noPlacement');
    return t('widgets.followOperator');
  }
  const position = dockChoices.value.find((choice) => choice.value === item.dock);
  return (position?.title ?? '') + ' · ' + Number(item.scale.toFixed(2)) + '×';
}

const fields = computed(() => {
  const item = widget.value;
  if (!item) return undefined;
  if ('columns' in item) return item.columns;
  if ('fields' in item) return item.fields;
  return undefined;
});

function choosePreset(value: OverlayPreset | null) {
  const item = widget.value;
  if (!item || !value) return;
  if ('columns' in item) item.columns = applyPreset(item.columns, value, false);
  if ('fields' in item) item.fields = applyPreset(item.fields, value, true);
}
</script>

<template>
  <template v-if="config && widget">
    <div class="keep-section">
      <div class="d-flex align-center justify-space-between flex-wrap ga-2">
        <div class="keep-description">
          <div class="text-body-2 font-weight-medium">{{ t('settings.keep') }}</div>
          <p class="retention-hint text-medium-emphasis">
            {{ t(live.isMacos ? 'settings.keepHintMac' : 'settings.keepHint') }}
          </p>
        </div>
        <v-select
          v-model="keepUntilNext"
          :aria-label="t('settings.keep')"
          :items="[
            {
              title: t(live.isMacos ? 'settings.keepUntilNextMac' : 'settings.keepUntilNext'),
              value: true,
            },
            { title: t('settings.timed'), value: false },
          ]"
          variant="outlined"
          density="compact"
          hide-details
          class="keep-choice"
        />
        <v-slider
          v-if="!keepUntilNext"
          :aria-label="t('settings.timed')"
          density="compact"
          v-model="config.keepSeconds"
          :min="1"
          :max="3600"
          :step="1"
          hide-details
          class="keep-slider"
        >
          <template #append>
            <span class="keep-readout">{{
              t('settings.keepSeconds', { seconds: config.keepSeconds })
            }}</span>
          </template>
        </v-slider>
      </div>
    </div>
    <section v-if="!live.isMacos" class="px-4 py-3 border-b">
      <WidgetSlider
        v-model="config.sampleHz"
        field="sampleHz"
        :label="t('settings.sampleHz')"
        :hint="t('settings.sampleHint')"
        class="mb-3"
      />
      <WidgetSlider
        v-model="config.cameraHz"
        field="cameraHz"
        :label="t('settings.cameraHz')"
        :hint="t('settings.cameraHint')"
        class="mb-3"
      />
      <WidgetSlider
        v-model="config.refreshHz"
        field="refreshHz"
        :label="t('settings.refreshHz')"
        :hint="t('settings.refreshHint')"
      />
      <v-switch
        v-model="config.recordCaptures"
        :label="t('settings.recordCaptures')"
        :hint="t('settings.recordHint')"
        persistent-hint
        density="compact"
        color="primary"
        class="mt-3"
      />
      <p class="text-body-small text-medium-emphasis mt-2">
        {{ t('settings.captureChangesApply') }}
      </p>
    </section>
    <div class="widget-layout">
      <div class="widget-list">
        <div class="text-label-medium text-medium-emphasis mx-2 mb-1">{{ t('widgets.list') }}</div>
        <div
          v-for="(item, id) in config.widgets"
          :key="id"
          class="widget-row"
          :class="{ 'is-selected': selected === id }"
        >
          <button
            type="button"
            class="widget-choice"
            :aria-pressed="selected === id"
            @click="selectWidget(id)"
          >
            <v-icon :icon="icons[id]" size="19" />
            <span>
              <span class="widget-name font-weight-medium">{{ t('widgets.names.' + id) }}</span>
              <span class="widget-summary text-medium-emphasis">{{ widgetSummary(item) }}</span>
            </span>
          </button>
          <v-switch
            v-model="item.enabled"
            color="primary"
            hide-details
            density="compact"
            :aria-label="t('widgets.enable', { name: t('widgets.names.' + id) })"
          />
        </div>
      </div>
      <section :key="selected" class="widget-editor">
        <div class="d-flex align-center justify-space-between flex-wrap ga-1 mb-2">
          <h2 class="text-title-medium">{{ t('widgets.names.' + selected) }}</h2>
          <v-btn
            v-if="selected !== 'heads'"
            :prepend-icon="mdiRestore"
            color="primary"
            size="small"
            variant="text"
            @click="resetPosition(selected)"
          >
            {{ t('widgets.resetPosition') }}
          </v-btn>
        </div>
        <v-select
          v-if="'dock' in widget"
          v-model="widget.dock"
          :items="dockChoices"
          :label="t('widgets.dock')"
          :hint="t('widgets.dockHint')"
          persistent-hint
          density="compact"
          variant="outlined"
          class="mb-1"
        />
        <template v-if="'fields' in widget">
          <v-alert
            v-if="
              !live.isMacos &&
              live.nativeStats &&
              widget.enabled &&
              live.snapshot.phase === 'live' &&
              !live.snapshot.board
            "
            type="warning"
            variant="tonal"
            density="compact"
            class="my-3"
            >{{ t('live.placementUnavailable') }}</v-alert
          >
          <v-alert type="info" variant="tonal" density="compact" class="my-3">
            {{ t(live.isMacos ? 'widgets.headsHintMac' : 'widgets.headsHint') }}
          </v-alert>
          <WidgetSlider v-model="widget.offsetY" field="offsetY" :label="t('widgets.offsetY')" />
        </template>
        <WidgetSlider v-model="widget.scale" field="scale" :label="t('widgets.scale')" />
        <WidgetSlider v-model="widget.opacity" field="opacity" :label="t('widgets.opacity')" />
        <div
          v-if="fields && live.nativeStats"
          class="d-flex flex-wrap align-center justify-space-between ga-2 mt-2"
        >
          <span class="text-label-large">{{ t('live.overlayPreset') }}</span>
          <v-btn-toggle
            :model-value="currentPreset(fields)"
            density="compact"
            variant="tonal"
            color="primary"
            mandatory
            @update:model-value="choosePreset"
          >
            <v-btn v-for="item in presets" :key="item.value" :value="item.value" size="small">
              {{ t(item.title) }}
            </v-btn>
          </v-btn-toggle>
        </div>
        <template v-if="'metric' in widget">
          <v-select
            :model-value="curveMetricValue(widget)"
            :items="metrics"
            :label="t('widgets.metric')"
            hide-details
            density="compact"
            variant="outlined"
            class="mt-3"
            @update:model-value="setCurveMetric"
          />
          <v-select
            v-model="widget.series"
            :items="series"
            :label="t('widgets.series')"
            hide-details
            density="compact"
            variant="outlined"
            class="mt-3"
          />
        </template>
        <v-btn
          class="mt-2"
          size="small"
          color="primary"
          variant="text"
          :prepend-icon="advanced ? mdiChevronUp : mdiChevronDown"
          :aria-expanded="advanced"
          @click="advanced = !advanced"
          >{{ t('widgets.moreStyles') }}</v-btn
        >
        <div v-if="advanced" class="pt-2">
          <StatFields
            v-if="'columns' in widget"
            v-model="widget.columns"
            :label="t('widgets.columns')"
          />
          <StatFields
            v-if="'fields' in widget"
            v-model="widget.fields"
            :label="t('widgets.fields')"
          />
          <WidgetSlider
            v-if="'maxRows' in widget"
            v-model="widget.maxRows"
            field="maxRows"
            :label="t('widgets.maxRows')"
          />
          <p class="text-caption text-medium-emphasis mb-2">{{ t('widgets.opacityHint') }}</p>
          <div class="d-flex flex-wrap ga-2">
            <ColorField v-model="widget.background" :label="t('widgets.background')" />
            <ColorField
              v-if="'barColor' in widget"
              v-model="widget.barColor"
              :label="t('widgets.barColor')"
            />
          </div>
          <template v-if="'metric' in widget">
            <WidgetSlider
              v-for="key in plotFields"
              :key="key"
              v-model="widget[key]"
              :field="key"
              :label="t(`widgets.${key}`)"
            />
            <v-switch
              v-model="widget.swapAxes"
              :label="t('widgets.swapAxes')"
              density="compact"
              color="primary"
              hide-details
            />
            <p class="text-caption text-medium-emphasis mb-2">{{ t('widgets.curveStyleHint') }}</p>
            <v-btn-toggle
              v-model="editingRate"
              mandatory
              variant="tonal"
              density="compact"
              color="primary"
            >
              <v-btn v-for="(style, rate) in styles" :key="rate" :value="rate">
                {{ t(`widgets.stats.${rate}`) }}
                <svg class="ml-2" width="46" height="20" viewBox="0 0 46 20" aria-hidden="true">
                  <path
                    :d="style.smooth ? 'M2 15 C12 15 12 5 23 5 S34 15 44 15' : 'M2 15 L23 5 L44 15'"
                    fill="none"
                    :stroke="style.palette[0]"
                    :stroke-width="style.lineWidth"
                    :stroke-dasharray="style.dashed ? '7 4' : undefined"
                  />
                </svg>
              </v-btn>
            </v-btn-toggle>
            <template v-if="lineStyle">
              <WidgetSlider
                v-model="lineStyle.lineWidth"
                field="lineWidth"
                :label="t('widgets.lineWidth')"
              />
              <div class="d-flex flex-wrap ga-4">
                <v-switch
                  v-model="lineStyle.dashed"
                  :label="t('widgets.dashed')"
                  density="compact"
                  color="primary"
                  hide-details
                />
                <v-switch
                  v-model="lineStyle.smooth"
                  :label="t('widgets.smooth')"
                  density="compact"
                  color="primary"
                  hide-details
                />
              </div>
              <fieldset class="border-0 my-3">
                <legend class="text-label-large mb-2">{{ t('widgets.palette') }}</legend>
                <div class="d-flex flex-wrap ga-2">
                  <ColorField
                    v-for="(_, index) in lineStyle.palette"
                    :key="index"
                    v-model="lineStyle.palette[index]"
                    :label="t('widgets.line', { number: index + 1 })"
                  />
                </div>
              </fieldset>
            </template>
          </template>
          <TextStyleFields
            v-if="'title' in widget"
            v-model="widget.title"
            :label="t('widgets.roles.title')"
          />
          <TextStyleFields
            v-if="'name' in widget"
            v-model="widget.name"
            :label="t('widgets.roles.name')"
          />
          <TextStyleFields
            v-if="'value' in widget"
            v-model="widget.value"
            :label="t('widgets.roles.value')"
          />
          <TextStyleFields
            v-if="'text' in widget"
            v-model="widget.text"
            :label="t('widgets.roles.text')"
          />
          <TextStyleFields
            v-if="'axis' in widget"
            v-model="widget.axis"
            :label="t('widgets.roles.axis')"
          />
        </div>
      </section>
    </div>
  </template>
</template>
<style scoped>
.keep-slider {
  flex: 1 1 190px;
  margin-inline: 10px 0;
}
.retention-hint {
  margin: 2px 0 0;
  font-size: 0.8rem;
  line-height: 1.45;
}
.keep-readout {
  display: inline-block;
  min-width: 58px;
  text-align: right;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.keep-section {
  padding: 12px 16px;
  border-bottom: 1px solid var(--card-border);
}
.keep-description {
  flex: 2 1 220px;
}
.keep-choice {
  flex: 0 1 auto;
  min-width: 170px;
}
.widget-layout {
  display: grid;
  grid-template-columns: minmax(232px, 32%) minmax(0, 1fr);
}
.widget-list {
  padding: 12px 10px;
  border-right: 1px solid var(--card-border);
}
.widget-row,
.widget-choice {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  border-radius: 10px;
}
.widget-row {
  padding-right: 8px;
  margin-block: 4px;
}
.widget-choice {
  flex: 1;
  text-align: left;
  padding: 9px 8px;
  color: inherit;
  border: 0;
  background: transparent;
  font: inherit;
  cursor: pointer;
}
.widget-name,
.widget-summary {
  display: block;
  font-size: 14px;
  line-height: 1.5;
}
.widget-summary {
  font-size: 12px;
}
.widget-choice:focus-visible {
  outline: 2px solid rgb(var(--v-theme-primary));
}
.widget-row:hover {
  background: rgb(var(--v-theme-surface-container));
}
.widget-row.is-selected {
  color: rgb(var(--v-theme-on-primary-container));
  background: rgb(var(--v-theme-primary-container));
}
.widget-row .v-switch {
  flex: 0 0 auto;
}
.widget-editor {
  min-width: 0;
  padding: 12px 16px;
}
@media (max-width: 700px) {
  .widget-layout {
    display: block;
  }
  .widget-list {
    border: 0;
    border-bottom: 1px solid var(--card-border);
  }
}
</style>
