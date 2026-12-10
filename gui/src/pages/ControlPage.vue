<script setup lang="ts">
import { mdiContentCopy, mdiPlay, mdiStop } from '@mdi/js';
import { ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { overlayReport } from '../api';
import { errorText } from '../i18n';
import { reportText } from '../report';
import { useOperatorsStore } from '../stores/operators';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';

const { t } = useI18n();
const overlay = useOverlayStore();
const settings = useSettingsStore();
const operators = useOperatorsStore();
/** What the last copy of the troubleshooting report did, until the overlay exits again. */
const copyNote = ref<string | null>(null);

watch(
  () => overlay.exitMessage,
  () => {
    copyNote.value = null;
  },
);

async function copyReport() {
  try {
    const report = await overlayReport();
    if (report === null) return;
    await navigator.clipboard.writeText(reportText(report));
    copyNote.value = t('report.copied');
  } catch (cause) {
    copyNote.value = t('report.copyFailed', { detail: errorText(cause) });
  }
}
</script>

<template>
  <v-card :title="t('control.title')" :subtitle="t('control.subtitle', { status: overlay.label })">
    <v-card-text>
      <p class="mb-4">{{ t('control.description') }}</p>
      <v-alert v-if="settings.dirty" type="info" variant="tonal" class="mb-4">
        {{ t('control.unsaved') }}
      </v-alert>
      <v-alert
        v-for="item in operators.skipped"
        :key="item.path"
        type="warning"
        variant="tonal"
        class="mb-4"
      >
        {{ t('operators.skipped', { path: item.path, detail: errorText(item.error) }) }}
      </v-alert>
      <v-alert v-if="overlay.exitMessage" type="warning" variant="tonal" class="mb-4">
        {{ t('control.exited', { message: overlay.exitMessage }) }}
        <div v-if="overlay.failed" class="d-flex align-center flex-wrap ga-2 mt-2">
          <v-btn :prepend-icon="mdiContentCopy" variant="text" size="small" @click="copyReport">
            {{ t('report.copy') }}
          </v-btn>
          <span v-if="copyNote" class="text-body-2">{{ copyNote }}</span>
        </div>
      </v-alert>
      <v-alert v-if="overlay.error" type="error" variant="tonal">{{ overlay.error }}</v-alert>
    </v-card-text>
    <v-card-actions>
      <v-btn
        :prepend-icon="mdiPlay"
        variant="flat"
        color="primary"
        :disabled="overlay.running"
        :loading="overlay.busy"
        @click="overlay.start"
      >
        {{ t('control.start') }}
      </v-btn>
      <v-btn
        :prepend-icon="mdiStop"
        variant="tonal"
        :disabled="!overlay.running || overlay.busy"
        @click="overlay.stop"
      >
        {{ t('control.stop') }}
      </v-btn>
    </v-card-actions>
  </v-card>
</template>
