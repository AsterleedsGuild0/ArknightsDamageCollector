<script setup lang="ts">
import { mdiAccountGroupOutline, mdiChartBoxOutline, mdiFolderOutline, mdiRefresh } from '@mdi/js';
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { errorText } from '../i18n';
import { useOperatorsStore } from '../stores/operators';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';

const { t, locale } = useI18n();
const settings = useSettingsStore();
const operators = useOperatorsStore();
const overlay = useOverlayStore();
const tab = ref<'overlay' | 'capture' | 'operators'>('overlay');
const saved = ref(false);

const percent = (value: number) => `${Math.round(value * 100)}%`;

/** A source by its host, which is enough to tell GitHub, jsDelivr, and a mirror apart. */
function source(url: string) {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

const tableText = computed(() => {
  const table = operators.table;
  if (!table) return t('operators.none');
  if (table.origin === 'bundled') return t('operators.bundled', { count: table.count });
  const time = new Intl.DateTimeFormat(locale.value, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(table.modified);
  return t('operators.downloaded', { count: table.count, time });
});

/** What the last update did, unless it failed. */
const outcomeText = computed(() => {
  const outcome = operators.outcome;
  if (outcome?.kind === 'updated') {
    const text = t('operators.updated', { source: source(outcome.url) });
    return overlay.running ? text + t('operators.restart') : text;
  }
  if (outcome?.kind === 'upToDate') return t('operators.upToDate', { source: source(outcome.url) });
  return null;
});

async function save() {
  saved.value = await settings.save();
}
</script>

<template>
  <v-card>
    <v-tabs v-model="tab">
      <v-tab value="overlay" :prepend-icon="mdiChartBoxOutline">{{
        t('settings.overlayTab')
      }}</v-tab>
      <v-tab value="capture" :prepend-icon="mdiFolderOutline">{{ t('settings.captureTab') }}</v-tab>
      <v-tab value="operators" :prepend-icon="mdiAccountGroupOutline">{{
        t('settings.operatorsTab')
      }}</v-tab>
    </v-tabs>
    <v-divider />

    <v-card-text v-if="settings.draft">
      <v-tabs-window v-model="tab">
        <v-tabs-window-item value="overlay">
          <v-slider
            v-model="settings.draft.scale"
            :label="t('settings.scale')"
            :min="0.25"
            :max="4"
            :step="0.05"
            thumb-label
            :hint="t('settings.scaleHint')"
            persistent-hint
            class="mb-6"
          >
            <template #append>{{ settings.draft.scale.toFixed(2) }}×</template>
          </v-slider>
          <v-slider
            v-model="settings.draft.anchorX"
            :label="t('settings.horizontal')"
            :min="0"
            :max="1"
            :step="0.01"
            class="mb-2"
          >
            <template #append>{{ percent(settings.draft.anchorX) }}</template>
          </v-slider>
          <v-slider
            v-model="settings.draft.anchorY"
            :label="t('settings.vertical')"
            :min="0"
            :max="1"
            :step="0.01"
            :hint="t('settings.positionHint')"
            persistent-hint
            class="mb-6"
          >
            <template #append>{{ percent(settings.draft.anchorY) }}</template>
          </v-slider>
          <v-slider
            v-model="settings.draft.keepSeconds"
            :label="t('settings.keep')"
            :min="0"
            :max="600"
            :step="5"
            :hint="t('settings.keepHint')"
            persistent-hint
          >
            <template #append>{{
              settings.draft.keepSeconds
                ? t('settings.keepSeconds', { seconds: settings.draft.keepSeconds })
                : t('settings.keepUntilNext')
            }}</template>
          </v-slider>
        </v-tabs-window-item>

        <v-tabs-window-item value="capture">
          <v-text-field
            v-model="settings.draft.outputDir"
            :label="t('settings.captureDir')"
            :placeholder="t('settings.captureDirPlaceholder')"
            :hint="t('settings.captureDirHint')"
            persistent-hint
          />
        </v-tabs-window-item>

        <v-tabs-window-item value="operators">
          <p class="mb-4">{{ tableText }}</p>
          <v-alert
            v-for="item in operators.skipped"
            :key="item.path"
            type="warning"
            variant="tonal"
            class="mb-4"
          >
            {{ t('operators.skipped', { path: item.path, detail: errorText(item.error) }) }}
          </v-alert>
          <v-alert v-if="operators.failure" type="error" variant="tonal" class="mb-4">
            {{ errorText(operators.failure) }}
          </v-alert>
          <v-alert
            v-if="operators.outcome?.kind === 'failed'"
            type="error"
            variant="tonal"
            class="mb-4"
          >
            {{ t('operators.failed') }}
            <div v-for="item in operators.outcome.failures" :key="item.url">
              {{
                t('operators.failure', { source: source(item.url), detail: errorText(item.cause) })
              }}
            </div>
          </v-alert>
          <v-alert
            v-else-if="outcomeText"
            :type="operators.outcome?.kind === 'updated' ? 'success' : 'info'"
            variant="tonal"
            class="mb-4"
          >
            {{ outcomeText }}
          </v-alert>
          <v-btn
            :prepend-icon="mdiRefresh"
            variant="tonal"
            :loading="operators.updating"
            class="mb-4"
            @click="operators.update"
          >
            {{ t('operators.update') }}
          </v-btn>
          <v-switch
            v-model="settings.draft.autoUpdateOperators"
            :label="t('operators.auto')"
            color="primary"
          />
          <v-text-field
            v-model="settings.draft.operatorsUrl"
            :label="t('operators.url')"
            placeholder="https://"
            :hint="t('operators.urlHint')"
            persistent-hint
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
      <v-btn variant="text" :disabled="!settings.dirty" @click="settings.revert">
        {{ t('settings.revert') }}
      </v-btn>
      <v-btn
        variant="flat"
        color="primary"
        :disabled="!settings.dirty"
        :loading="settings.saving"
        @click="save"
      >
        {{ t('settings.save') }}
      </v-btn>
    </v-card-actions>
  </v-card>
  <v-snackbar v-model="saved" timeout="2000">{{ t('settings.saved') }}</v-snackbar>
</template>
