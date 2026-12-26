<script setup lang="ts">
import { useI18n } from 'vue-i18n';
import { useSettingsStore } from '../stores/settings';

defineProps<{ tab?: 'overlay' | 'capture' | 'operators' }>();
defineEmits<{ open: [tab: 'capture' | 'operators'] }>();
const { t } = useI18n();
const settings = useSettingsStore();
</script>

<template>
  <div v-if="settings.error || settings.fieldError" class="settings-issues">
    <v-alert v-if="settings.error" type="error" variant="tonal" density="compact">
      <div :key="settings.error" class="operation-error">{{ settings.error }}</div>
    </v-alert>
    <v-alert v-if="settings.fieldError" type="error" variant="tonal" density="compact">
      {{ settings.fieldError }}
      <v-btn
        v-if="settings.invalidTab && settings.invalidTab !== tab"
        size="small"
        variant="text"
        @click="$emit('open', settings.invalidTab)"
      >
        {{ t(settings.invalidTab === 'capture' ? 'settings.captureTab' : 'settings.operatorsTab') }}
      </v-btn>
    </v-alert>
  </div>
</template>

<style scoped>
.settings-issues {
  display: grid;
  gap: 8px;
}
/* Scroll long details inside Vuetify's vertically centered alert content. */
.operation-error {
  max-height: 4.5em;
  overflow: auto;
  overflow-wrap: anywhere;
}
</style>
