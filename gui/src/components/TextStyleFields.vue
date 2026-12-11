<script setup lang="ts">
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';
import type { TextStyle } from '../overlayConfig';
import { useLiveStore } from '../stores/live';
import ColorField from './ColorField.vue';
import WidgetSlider from './WidgetSlider.vue';

defineProps<{ label: string }>();
const style = defineModel<TextStyle>({ required: true });
const { t } = useI18n();
const live = useLiveStore();
const macFonts = [
  'PingFang SC',
  'Hiragino Sans GB',
  'SF Pro',
  'SF Mono',
  'Menlo',
  'Helvetica Neue',
];
const winFonts = ['Microsoft YaHei', 'Segoe UI', 'SimHei', 'SimSun', 'Arial', 'Consolas'];
const fonts = computed(() => (live.nativeStats ? macFonts : winFonts));

function update<K extends keyof TextStyle>(key: K, value: TextStyle[K]) {
  style.value = { ...style.value, [key]: value };
}
</script>

<template>
  <fieldset class="border rounded pa-3 mt-3">
    <legend class="text-label-large px-1">{{ label }}</legend>
    <v-combobox
      :model-value="style.font"
      :items="fonts"
      :label="t('widgets.font')"
      :placeholder="t('widgets.defaultFont')"
      persistent-placeholder
      clearable
      hide-details
      @update:model-value="update('font', $event ?? '')"
    />
    <WidgetSlider
      field="size"
      :model-value="style.size"
      :label="t('widgets.fontSize')"
      @update:model-value="update('size', $event)"
    />
    <div class="d-flex align-center flex-wrap ga-4">
      <v-switch
        :model-value="style.bold"
        :label="t('widgets.bold')"
        hide-details
        color="primary"
        @update:model-value="update('bold', $event === true)"
      />
      <ColorField
        :model-value="style.color"
        :label="t('widgets.textColor')"
        @update:model-value="update('color', $event)"
      />
    </div>
  </fieldset>
</template>
