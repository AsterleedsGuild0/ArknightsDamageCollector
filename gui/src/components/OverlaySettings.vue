<script setup lang="ts">
import { mdiRestore } from '@mdi/js';
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import {
  curveMetrics,
  curveSeries,
  overlayDefaults,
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
const lastTimedKeep = ref(30);

watch(
  () => config.value?.keepSeconds,
  (seconds) => {
    if (typeof seconds === 'number' && seconds >= 5) {
      lastTimedKeep.value = Math.min(600, seconds);
    }
  },
  { immediate: true },
);

const keepUntilNext = computed({
  get: () => (config.value?.keepSeconds ?? 0) === 0,
  set(untilNext: boolean) {
    if (!config.value) return;
    if (untilNext) {
      if (config.value.keepSeconds >= 5) {
        lastTimedKeep.value = Math.min(600, config.value.keepSeconds);
      }
      config.value.keepSeconds = 0;
    } else {
      config.value.keepSeconds = Math.max(5, lastTimedKeep.value);
    }
  },
});

const keepSliderMin = computed(() => {
  const seconds = config.value?.keepSeconds ?? 0;
  return seconds > 0 && seconds < 5 ? 1 : 5;
});
const keepSliderMax = computed(() => Math.max(600, config.value?.keepSeconds ?? 600));
const keepTicks = computed(() => ({
  5: t('settings.keepSeconds', { seconds: 5 }),
  150: t('settings.keepSeconds', { seconds: 150 }),
  300: t('settings.keepSeconds', { seconds: 300 }),
  450: t('settings.keepSeconds', { seconds: 450 }),
  600: t('settings.keepSeconds', { seconds: 600 }),
}));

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
const presets: { value: OverlayPreset; title: string }[] = [
  { value: 'dps', title: 'live.overlayPresetDps' },
  { value: 'hps', title: 'live.overlayPresetHps' },
  { value: 'both', title: 'live.overlayPresetBoth' },
];
const plotFields = ['windowSeconds', 'width', 'height', 'lineWidth'] as const;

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

function setCurveMetric(
  widget: { metric: (typeof curveMetrics)[number]; dualAxis: boolean },
  choice: CurveMetricChoice,
) {
  if (choice === 'dual') {
    widget.metric = 'dps';
    widget.dualAxis = true;
  } else {
    widget.metric = choice;
    widget.dualAxis = false;
  }
}

function resetPosition(id: PositionedId) {
  const { x, y, scale } = overlayDefaults.widgets[id];
  if (config.value) Object.assign(config.value.widgets[id], { x, y, scale });
}
</script>

<template>
  <template v-if="config">
    <div class="keep-section mb-6">
      <div class="d-flex align-center justify-space-between flex-wrap ga-2">
        <span class="text-body-2 font-weight-medium">{{ t('settings.keep') }}</span>
        <v-switch
          v-model="keepUntilNext"
          :label="t('settings.keepUntilNext')"
          color="primary"
          density="compact"
          hide-details
        />
      </div>
      <v-slider
        v-if="!keepUntilNext"
        v-model="config.keepSeconds"
        :min="keepSliderMin"
        :max="keepSliderMax"
        :step="keepSliderMin === 1 ? 1 : 5"
        :ticks="keepTicks"
        show-ticks="always"
        :tick-size="3"
        hide-details
        class="keep-slider mt-1"
      >
        <template #append>
          <span class="keep-readout">{{
            t('settings.keepSeconds', { seconds: config.keepSeconds })
          }}</span>
        </template>
      </v-slider>
      <p class="text-caption text-medium-emphasis mt-1 mb-0">{{ t('settings.keepHint') }}</p>
    </div>

    <v-expansion-panels>
      <v-expansion-panel v-for="(widget, id) in config.widgets" :key="id">
        <v-expansion-panel-title>
          {{ t(`widgets.names.${id}`) }}
          <v-chip class="ms-2" size="small" :color="widget.enabled ? 'primary' : undefined">
            {{ t(widget.enabled ? 'widgets.enabled' : 'widgets.disabled') }}
          </v-chip>
        </v-expansion-panel-title>
        <v-expansion-panel-text>
          <v-switch
            v-model="widget.enabled"
            :label="t('widgets.enabled')"
            hide-details
            color="primary"
          />
          <div :class="{ 'widget-disabled-body': !widget.enabled }">
            <WidgetSlider v-model="widget.scale" field="scale" :label="t('widgets.scale')" />
            <WidgetSlider
              v-model="widget.opacity"
              field="opacity"
              :label="t('widgets.opacity')"
              :hint="t('widgets.opacityHint')"
            />
            <div class="d-flex flex-wrap ga-2 my-2">
              <ColorField v-model="widget.background" :label="t('widgets.background')" />
              <v-btn
                v-if="id !== 'heads'"
                :prepend-icon="mdiRestore"
                variant="text"
                @click="resetPosition(id)"
                >{{ t('widgets.resetPosition') }}</v-btn
              >
            </div>

            <template v-if="'columns' in widget">
              <div v-if="live.nativeStats" class="mt-3">
                <div class="text-label-large mb-1">{{ t('live.overlayPreset') }}</div>
                <v-btn-toggle
                  :model-value="currentPreset(widget.columns)"
                  density="compact"
                  variant="outlined"
                  color="primary"
                  @update:model-value="
                    (value) =>
                      value &&
                      (widget.columns = applyPreset(widget.columns, value as OverlayPreset, false))
                  "
                >
                  <v-btn v-for="item in presets" :key="item.value" :value="item.value" size="small">
                    {{ t(item.title) }}
                  </v-btn>
                </v-btn-toggle>
              </div>
              <StatFields v-model="widget.columns" :label="t('widgets.columns')" />
            </template>
            <template v-if="'maxRows' in widget">
              <WidgetSlider
                v-model="widget.maxRows"
                field="maxRows"
                :label="t('widgets.maxRows')"
              />
              <ColorField v-model="widget.barColor" :label="t('widgets.barColor')" />
            </template>
            <template v-if="'metric' in widget">
              <v-select
                :model-value="curveMetricValue(widget)"
                :items="metrics"
                :label="t('widgets.metric')"
                hide-details
                class="mt-3"
                @update:model-value="
                  (value) => value && setCurveMetric(widget, value as CurveMetricChoice)
                "
              />
              <v-select
                v-model="widget.series"
                :items="series"
                :label="t('widgets.series')"
                hide-details
                class="mt-3"
              />
              <WidgetSlider
                v-for="key in plotFields"
                :key="key"
                v-model="widget[key]"
                :field="key"
                :label="t(`widgets.${key}`)"
              />
              <fieldset class="border-0 my-3">
                <legend class="text-label-large mb-2">{{ t('widgets.palette') }}</legend>
                <div class="d-flex flex-wrap ga-2">
                  <ColorField
                    v-for="(_, index) in widget.palette"
                    :key="index"
                    v-model="widget.palette[index]"
                    :label="t('widgets.line', { number: index + 1 })"
                  />
                </div>
              </fieldset>
            </template>
            <template v-if="'fields' in widget">
              <v-alert
                v-if="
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
                {{ t('widgets.headsHint') }}
              </v-alert>
              <WidgetSlider
                v-model="widget.offsetY"
                field="offsetY"
                :label="t('widgets.offsetY')"
              />
              <div v-if="live.nativeStats" class="mt-3">
                <div class="text-label-large mb-1">{{ t('live.overlayPreset') }}</div>
                <v-btn-toggle
                  :model-value="currentPreset(widget.fields)"
                  density="compact"
                  variant="outlined"
                  color="primary"
                  @update:model-value="
                    (value) =>
                      value &&
                      (widget.fields = applyPreset(widget.fields, value as OverlayPreset, true))
                  "
                >
                  <v-btn v-for="item in presets" :key="item.value" :value="item.value" size="small">
                    {{ t(item.title) }}
                  </v-btn>
                </v-btn-toggle>
              </div>
              <StatFields v-model="widget.fields" :label="t('widgets.fields')" />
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
        </v-expansion-panel-text>
      </v-expansion-panel>
    </v-expansion-panels>
  </template>
</template>

<style scoped>
.keep-slider :deep(.v-slider__container) {
  margin-bottom: 18px;
}

.keep-slider :deep(.v-slider-track__tick-label) {
  font-size: 0.72rem;
  font-variant-numeric: tabular-nums;
  opacity: 0.72;
}

.keep-readout {
  display: inline-block;
  min-width: 58px;
  text-align: right;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.widget-disabled-body {
  opacity: 0.62;
  transition: opacity 150ms ease;
}
</style>
