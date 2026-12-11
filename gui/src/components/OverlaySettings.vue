<script setup lang="ts">
import { mdiRestore } from '@mdi/js';
import { computed } from 'vue';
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

function currentPreset(fields: StatFieldsMap): OverlayPreset {
  const hasDamage = fields.damage || fields.dps;
  if (hasDamage && fields.hps) return 'both';
  if (fields.hps && !hasDamage) return 'hps';
  return 'dps';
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
    <v-slider
      v-model="config.keepSeconds"
      :label="t('settings.keep')"
      :min="0"
      :max="600"
      :step="5"
      :hint="t('settings.keepHint')"
      persistent-hint
      class="mb-6"
    >
      <template #append>{{
        config.keepSeconds
          ? t('settings.keepSeconds', { seconds: config.keepSeconds })
          : t('settings.keepUntilNext')
      }}</template>
    </v-slider>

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
          <WidgetSlider v-model="widget.scale" field="scale" :label="t('widgets.scale')" />
          <WidgetSlider v-model="widget.opacity" field="opacity" :label="t('widgets.opacity')" />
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
                mandatory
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
            <WidgetSlider v-model="widget.maxRows" field="maxRows" :label="t('widgets.maxRows')" />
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
            <WidgetSlider v-model="widget.offsetY" field="offsetY" :label="t('widgets.offsetY')" />
            <div v-if="live.nativeStats" class="mt-3">
              <div class="text-label-large mb-1">{{ t('live.overlayPreset') }}</div>
              <v-btn-toggle
                :model-value="currentPreset(widget.fields)"
                mandatory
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
        </v-expansion-panel-text>
      </v-expansion-panel>
    </v-expansion-panels>
  </template>
</template>
