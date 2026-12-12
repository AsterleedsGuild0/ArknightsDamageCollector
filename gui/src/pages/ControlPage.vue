<script setup lang="ts">
import { mdiContentCopy, mdiPlay, mdiRestore, mdiStop } from '@mdi/js';
import { computed, ref, shallowRef } from 'vue';
import { useI18n } from 'vue-i18n';
import { copyText, type OverlayExit } from '../api';
import { errorText } from '../i18n';
import { reportText } from '../report';
import { useOperatorsStore } from '../stores/operators';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';

const { t } = useI18n();
const overlay = useOverlayStore();
const settings = useSettingsStore();
const operators = useOperatorsStore();
const positionsRestored = ref(false);

async function restorePositions() {
  positionsRestored.value = await settings.restorePositions();
}

const copied = shallowRef<{ exit: OverlayExit; error: unknown } | null>(null);

function isCurrent(exit: OverlayExit) {
  const current = overlay.exit;
  // The stderr reader may deliver the last line after the first poll sees the exit.
  return current?.id === exit.id && current.message === exit.message;
}

const copyNote = computed(() => {
  const result = copied.value;
  if (result === null || !isCurrent(result.exit)) return null;
  return result.error === null ? t('report.copied') : errorText(result.error);
});

async function copyReport() {
  const exit = overlay.exit;
  if (exit === null) return;
  let error: unknown = null;
  try {
    await copyText(reportText(exit));
  } catch (cause) {
    error = cause;
  }
  // A late result must not replace feedback for a newer exit.
  if (isCurrent(exit)) copied.value = { exit, error };
}
</script>

<template>
  <v-card :title="t('control.title')" :subtitle="t('control.subtitle', { status: overlay.label })">
    <v-card-text>
      <p class="mb-4">{{ t('control.description') }}</p>
      <v-switch
        :model-value="overlay.editing"
        :disabled="!overlay.running || overlay.busy || overlay.changingEdit"
        :loading="overlay.changingEdit"
        :label="t('control.editMode')"
        :hint="t('control.editHint')"
        color="primary"
        persistent-hint
        class="mb-4"
        @update:model-value="overlay.setEdit($event === true)"
      />
      <v-alert v-if="settings.error" type="error" variant="tonal" class="mb-4">
        {{ settings.error }}
      </v-alert>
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
      <v-alert
        v-if="overlay.exit && (overlay.exit.message || overlay.failed)"
        type="warning"
        variant="tonal"
        class="mb-4"
      >
        {{
          overlay.exit.message
            ? t('control.exited', { message: overlay.exit.message })
            : t('control.exitedSilently')
        }}
        <template v-if="overlay.failed">
          <p class="text-body-2 mt-2">{{ t('report.contents') }}</p>
          <div class="d-flex align-center flex-wrap ga-2 mt-1">
            <v-btn :prepend-icon="mdiContentCopy" variant="text" size="small" @click="copyReport">
              {{ t('report.copy') }}
            </v-btn>
            <span v-if="copyNote" class="text-body-2">{{ copyNote }}</span>
          </div>
        </template>
      </v-alert>
      <v-alert v-if="overlay.error" type="error" variant="tonal">{{ overlay.error }}</v-alert>
    </v-card-text>
    <v-card-actions class="flex-wrap">
      <v-btn
        :prepend-icon="mdiPlay"
        :variant="overlay.running ? 'tonal' : 'flat'"
        color="primary"
        :disabled="overlay.running"
        :loading="overlay.busy"
        @click="overlay.start"
      >
        {{ t('control.start') }}
      </v-btn>
      <v-btn
        :prepend-icon="mdiStop"
        :variant="overlay.running ? 'flat' : 'tonal'"
        :color="overlay.running ? 'error' : undefined"
        :disabled="!overlay.running || overlay.busy"
        @click="overlay.stop"
      >
        {{ t('control.stop') }}
      </v-btn>
      <v-spacer />
      <v-btn
        :prepend-icon="mdiRestore"
        variant="tonal"
        :disabled="!settings.saved || settings.saving"
        @click="restorePositions"
      >
        {{ t('control.restorePositions') }}
      </v-btn>
    </v-card-actions>
  </v-card>
  <v-snackbar v-model="positionsRestored" location="top" timeout="2400">
    {{ t('control.positionsRestored') }}
  </v-snackbar>
</template>
