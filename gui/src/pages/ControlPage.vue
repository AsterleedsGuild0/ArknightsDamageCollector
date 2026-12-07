<script setup lang="ts">
import { mdiPlay, mdiStop } from '@mdi/js';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';

const overlay = useOverlayStore();
const settings = useSettingsStore();
</script>

<template>
  <v-card title="Damage overlay" :subtitle="`Status: ${overlay.label}`">
    <v-card-text>
      <p class="mb-4">
        Starts the overlay with the saved settings. The overlay runs the collector and draws
        per-operator damage over the game window; stopping it also stops the collector.
      </p>
      <v-alert v-if="settings.dirty" type="info" variant="tonal" class="mb-4">
        Settings have unsaved changes; the overlay uses the saved settings.
      </v-alert>
      <v-alert v-if="overlay.exitMessage" type="warning" variant="tonal" class="mb-4">
        The overlay exited: {{ overlay.exitMessage }}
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
        Start
      </v-btn>
      <v-btn
        :prepend-icon="mdiStop"
        variant="tonal"
        :disabled="!overlay.running || overlay.busy"
        @click="overlay.stop"
      >
        Stop
      </v-btn>
    </v-card-actions>
  </v-card>
</template>
