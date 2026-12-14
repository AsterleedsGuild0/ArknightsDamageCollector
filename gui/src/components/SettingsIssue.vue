<script setup lang="ts">
import { useI18n } from 'vue-i18n';
import { useSettingsStore } from '../stores/settings';

defineProps<{ tab?: 'overlay' | 'capture' | 'operators' }>();
defineEmits<{ open: [tab: 'capture' | 'operators'] }>();
const { t } = useI18n();
const settings = useSettingsStore();
</script>

<template>
  <v-alert v-if="settings.error" type="error" variant="tonal" density="compact">
    {{ settings.error }}
    <v-btn
      v-if="settings.invalidTab && settings.invalidTab !== tab"
      size="small"
      variant="text"
      @click="$emit('open', settings.invalidTab)"
    >
      {{ t(settings.invalidTab === 'capture' ? 'settings.captureTab' : 'settings.operatorsTab') }}
    </v-btn>
  </v-alert>
</template>
