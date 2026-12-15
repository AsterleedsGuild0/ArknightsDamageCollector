<script setup lang="ts">
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';
import { ranges } from '../overlayConfig';

const props = defineProps<{
  field: keyof typeof ranges;
  label: string;
  hint?: string;
}>();
const value = defineModel<number>({ required: true });
const { t } = useI18n();

const isScale = computed(() => props.field === 'scale');
const isOpacity = computed(() => props.field === 'opacity');
const isOffsetY = computed(() => props.field === 'offsetY');

/**
 * Physical track bounds:
 * - `scale`: log2(-2..+2) so 1× sits at exact 50% center, 0.5× at 25%, 2× at 75%.
 * - `opacity`: 0..1 track so 50% sits at exact 50% center while clamping updates to >= 10%.
 * - others: direct linear bounds from shared `ranges`.
 */
const sliderBounds = computed(() => {
  if (isScale.value) return { min: -2, max: 2, step: 0.05 };
  if (isOpacity.value) return { min: 0, max: 1, step: 0.05 };
  return ranges[props.field];
});

const ticks = computed((): Record<number, string> | undefined => {
  if (isScale.value) return { [-2]: '0.25×', [-1]: '0.5×', 0: '1×', 1: '2×', 2: '4×' };
  if (isOpacity.value) return { 0.1: '10%', 0.5: '50%', 1: '100%' };
  if (isOffsetY.value) return { [-300]: '-300', 0: '0', 300: '+300' };
  return undefined;
});

const sliderValue = computed({
  get(): number {
    if (isScale.value) {
      const clamped = Math.min(ranges.scale.max, Math.max(ranges.scale.min, value.value));
      return Math.log2(clamped);
    }
    return value.value;
  },
  set(next: number) {
    if (isScale.value) {
      if (Math.abs(next) < 0.001) {
        value.value = 1;
        return;
      }
      const raw = Math.pow(2, next);
      const snapped = raw < 1 ? Math.round(raw * 100) / 100 : Math.round(raw * 20) / 20;
      value.value = Math.min(ranges.scale.max, Math.max(ranges.scale.min, snapped));
      return;
    }
    if (isOpacity.value) {
      const snapped = Math.round(next * 20) / 20;
      value.value = Math.min(ranges.opacity.max, Math.max(ranges.opacity.min, snapped));
      return;
    }
    value.value = next;
  },
});

const display = computed(() => {
  if (isScale.value) return `${Number(value.value.toFixed(2))}×`;
  if (isOpacity.value) return `${Math.round(value.value * 100)}%`;
  if (props.field === 'windowSeconds') return t('settings.keepSeconds', { seconds: value.value });
  if (props.field === 'maxRows') return t('widgets.rowsValue', { count: value.value });
  if (props.field === 'sampleHz' || props.field === 'refreshHz') return `${value.value} Hz`;
  if (isOffsetY.value) return `${value.value > 0 ? `+${value.value}` : value.value} px`;
  if (
    props.field === 'size' ||
    props.field === 'width' ||
    props.field === 'height' ||
    props.field === 'lineWidth'
  ) {
    return `${value.value} px`;
  }
  return String(value.value);
});
</script>

<template>
  <v-slider
    v-model="sliderValue"
    density="compact"
    v-bind="sliderBounds"
    :label="label"
    :aria-label="label"
    :aria-valuetext="display"
    :hint="hint"
    :persistent-hint="Boolean(hint)"
    :ticks="ticks"
    :show-ticks="ticks ? 'always' : false"
    :tick-size="ticks ? 3 : 2"
    :hide-details="!hint"
    :class="[
      'widget-slider',
      { 'widget-slider--ticks': Boolean(ticks), 'widget-slider--opacity': isOpacity },
    ]"
  >
    <template #append>
      <span class="slider-readout">{{ display }}</span>
    </template>
  </v-slider>
</template>

<style scoped>
.widget-slider--ticks :deep(.v-slider__container) {
  margin-bottom: 18px;
}

.widget-slider--ticks :deep(.v-slider-track__tick-label) {
  font-size: 0.72rem;
  font-variant-numeric: tabular-nums;
  opacity: 0.72;
}

.widget-slider--opacity :deep(.v-slider-track__background) {
  background: linear-gradient(
    to right,
    rgba(var(--v-theme-on-surface), 0.14) 0%,
    rgba(var(--v-theme-on-surface), 0.14) 10%,
    currentColor 10%,
    currentColor 100%
  );
}

.slider-readout {
  display: inline-block;
  min-width: 58px;
  text-align: right;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
</style>
