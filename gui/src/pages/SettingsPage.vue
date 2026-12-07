<script setup lang="ts">
import { mdiChartBoxOutline, mdiFolderOutline } from '@mdi/js';
import { ref } from 'vue';
import { useSettingsStore } from '../stores/settings';

const settings = useSettingsStore();
const tab = ref<'overlay' | 'capture'>('overlay');
const saved = ref(false);

const percent = (value: number) => `${Math.round(value * 100)}%`;

async function save() {
  saved.value = await settings.save();
}
</script>

<template>
  <v-card>
    <v-tabs v-model="tab">
      <v-tab value="overlay" :prepend-icon="mdiChartBoxOutline">Overlay</v-tab>
      <v-tab value="capture" :prepend-icon="mdiFolderOutline">Capture</v-tab>
    </v-tabs>
    <v-divider />

    <v-card-text v-if="settings.draft">
      <v-tabs-window v-model="tab">
        <v-tabs-window-item value="overlay">
          <v-slider
            v-model="settings.draft.scale"
            label="Panel scale"
            :min="0.25"
            :max="4"
            :step="0.05"
            thumb-label
            hint="Multiplier on top of the size derived from the game height"
            persistent-hint
            class="mb-6"
          >
            <template #append>{{ settings.draft.scale.toFixed(2) }}×</template>
          </v-slider>
          <v-slider
            v-model="settings.draft.anchorX"
            label="Horizontal position"
            :min="0"
            :max="1"
            :step="0.01"
            class="mb-2"
          >
            <template #append>{{ percent(settings.draft.anchorX) }}</template>
          </v-slider>
          <v-slider
            v-model="settings.draft.anchorY"
            label="Vertical position"
            :min="0"
            :max="1"
            :step="0.01"
            hint="Panel top-left corner as a share of the game window"
            persistent-hint
          >
            <template #append>{{ percent(settings.draft.anchorY) }}</template>
          </v-slider>
        </v-tabs-window-item>

        <v-tabs-window-item value="capture">
          <v-text-field
            v-model="settings.draft.outputDir"
            label="Capture directory"
            placeholder="Collector default"
            hint="An absolute path; leave empty for the collector default. Under Proton, Linux paths are passed as Z: paths."
            persistent-hint
            class="mb-6"
          />
          <v-switch
            v-model="settings.draft.allowUac"
            label="Allow one UAC prompt when Windows denies read access"
            color="primary"
          />
        </v-tabs-window-item>
      </v-tabs-window>
      <v-alert v-if="settings.error" type="error" variant="tonal" class="mt-4">
        {{ settings.error }}
      </v-alert>
    </v-card-text>
    <v-card-text v-else-if="settings.error">
      <v-alert type="error" variant="tonal">{{ settings.error }}</v-alert>
    </v-card-text>

    <v-card-actions>
      <v-spacer />
      <v-btn variant="text" :disabled="!settings.dirty" @click="settings.revert">Revert</v-btn>
      <v-btn
        variant="flat"
        color="primary"
        :disabled="!settings.dirty"
        :loading="settings.saving"
        @click="save"
      >
        Save
      </v-btn>
    </v-card-actions>
  </v-card>
  <v-snackbar v-model="saved" timeout="2000">Settings saved</v-snackbar>
</template>
