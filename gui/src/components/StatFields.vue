<script setup lang="ts">
import { useI18n } from 'vue-i18n';
import { statFields, type StatFields } from '../overlayConfig';

defineProps<{ label: string }>();
const fields = defineModel<StatFields>({ required: true });
const { t } = useI18n();
</script>

<template>
  <fieldset class="border-0 mt-3">
    <legend class="text-label-large">{{ label }}</legend>
    <div class="d-flex flex-wrap ga-2">
      <v-checkbox-btn
        v-for="key in statFields"
        :key="key"
        :model-value="fields[key]"
        :label="t(`widgets.stats.${key}`)"
        color="primary"
        @update:model-value="fields = { ...fields, [key]: $event === true }"
      />
    </div>
  </fieldset>
</template>
