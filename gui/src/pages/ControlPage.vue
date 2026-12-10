<script setup lang="ts">
import { mdiPlay, mdiStop } from '@mdi/js';
import { useI18n } from 'vue-i18n';
import { errorText } from '../i18n';
import { useOperatorsStore } from '../stores/operators';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';

const { t } = useI18n();
const overlay = useOverlayStore();
const settings = useSettingsStore();
const operators = useOperatorsStore();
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
      <v-alert v-if="overlay.exitMessage" type="warning" variant="tonal" class="mb-4">
        {{ t('control.exited', { message: overlay.exitMessage }) }}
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
