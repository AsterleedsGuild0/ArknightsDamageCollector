<script setup lang="ts">
import {
  mdiAccountGroupOutline,
  mdiChartBoxOutline,
  mdiFolderOutline,
  mdiRefresh,
  mdiRestore,
} from '@mdi/js';
import { computed, ref, shallowRef } from 'vue';
import { useI18n } from 'vue-i18n';
import OverlaySettings from '../components/OverlaySettings.vue';
import { errorText } from '../i18n';
import { useOperatorsStore } from '../stores/operators';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';
import { useLiveStore } from '../stores/live';

const { t, locale } = useI18n();
const settings = useSettingsStore();
const operators = useOperatorsStore();
const overlay = useOverlayStore();
const live = useLiveStore();
const tab = ref<'overlay' | 'capture' | 'operators'>('overlay');
const saved = ref(false);
const restored = ref(false);
const retryUndo = ref(false);
const undo = shallowRef<() => Promise<boolean>>();

async function restoreDefaults() {
  saved.value = false;
  retryUndo.value = false;
  undo.value = await settings.restoreOverlayDefaults();
  restored.value = !!undo.value;
}

async function undoRestore() {
  if (!undo.value || settings.saving || !settings.canUndoOverlay) return;
  restored.value = false;
  // Keep a failed disk write retryable after the snackbar times out. A
  // committed undo (even with a delivery error) consumes the reset.
  retryUndo.value = !(await undo.value());
}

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
    return overlay.running
      ? text + t(live.isMacos ? 'live.restartNames' : 'operators.restart')
      : text;
  }
  if (outcome?.kind === 'upToDate') return t('operators.upToDate', { source: source(outcome.url) });
  return null;
});

async function save() {
  restored.value = false;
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
        <v-tabs-window-item value="overlay" :inert="settings.saving">
          <OverlaySettings />
        </v-tabs-window-item>

        <v-tabs-window-item value="capture">
          <p class="mb-4">
            {{ t(live.isMacos ? 'live.unverifiedHint' : 'settings.estimateHint') }}
          </p>
          <v-text-field
            v-model="settings.draft.outputDir"
            :label="t('settings.captureDir')"
            :placeholder="t('settings.captureDirPlaceholder')"
            :hint="t(live.isMacos ? 'live.captureDirHint' : 'settings.captureDirHint')"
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

    <v-card-actions class="flex-wrap">
      <v-btn
        v-if="tab === 'overlay' && settings.draft"
        :prepend-icon="mdiRestore"
        variant="tonal"
        :disabled="settings.saving || settings.overlayAtDefaults"
        @click="restoreDefaults"
      >
        {{ t('settings.restoreDefaults') }}
      </v-btn>
      <v-btn
        v-if="tab === 'overlay' && retryUndo && settings.canUndoOverlay"
        :disabled="settings.saving"
        @click="undoRestore"
      >
        {{ t('settings.retryUndo') }}
      </v-btn>
      <v-spacer />
      <v-btn variant="text" :disabled="!settings.dirty || settings.saving" @click="settings.revert">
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
  <v-snackbar v-model="restored" location="top end" min-width="0" timeout="6000">
    {{ t('settings.defaultsRestored') }}
    <template #actions>
      <v-btn v-if="settings.canUndoOverlay" :disabled="settings.saving" @click="undoRestore">
        {{ t('settings.undo') }}
      </v-btn>
    </template>
  </v-snackbar>
</template>
