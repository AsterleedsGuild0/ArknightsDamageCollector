<script setup lang="ts">
import {
  mdiAccountGroupOutline,
  mdiChartBoxOutline,
  mdiFolderOutline,
  mdiRefresh,
  mdiRestore,
} from '@mdi/js';
import { computed, onActivated, onMounted, ref, shallowRef, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import OverlaySettings from '../components/OverlaySettings.vue';
import SettingsIssue from '../components/SettingsIssue.vue';
import { enhancedCollectorAvailable } from '../api';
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
const tab = defineModel<'overlay' | 'capture' | 'operators'>('tab', { required: true });
const restored = ref(false);
const undo = shallowRef<() => Promise<boolean>>();
const enhancedAvailable = ref(true);
let availabilityCheck = 0;

async function refreshEnhancedAvailability() {
  if (live.isMacos) return;
  const req = ++availabilityCheck;
  const path = settings.draft?.collectorPath ?? '';
  try {
    const ok = await enhancedCollectorAvailable(path);
    if (req === availabilityCheck) enhancedAvailable.value = ok;
  } catch {
    if (req === availabilityCheck) enhancedAvailable.value = false;
  }
}

onMounted(() => void refreshEnhancedAvailability());
onActivated(() => void refreshEnhancedAvailability());
watch(
  () => [settings.draft?.collectorPath, tab.value] as const,
  () => void refreshEnhancedAvailability(),
);

const collectorModeItems = computed(() => [
  { title: t('settings.collectorModes.auto'), value: 'auto' },
  { title: t('settings.collectorModes.readonly'), value: 'readonly' },
  {
    title: t('settings.collectorModes.enhanced'),
    value: 'enhanced',
    props: { disabled: !enhancedAvailable.value },
  },
]);
const enhancedBlocked = computed(
  () =>
    !live.isMacos &&
    !enhancedAvailable.value &&
    settings.draft?.collectorMode === 'enhanced',
);

async function restoreDefaults() {
  undo.value = await settings.restoreOverlayDefaults();
  restored.value = !!undo.value;
}

async function undoRestore() {
  if (!undo.value || settings.saving || !settings.canUndoOverlay) return;
  restored.value = false;
  await undo.value();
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
  await settings.save();
}
</script>

<template>
  <section class="surface-card settings-panel">
    <v-tabs v-model="tab" density="compact" color="primary" class="bg-surface-container-low">
      <v-tab value="overlay" :prepend-icon="mdiChartBoxOutline">{{
        t('settings.overlayTab')
      }}</v-tab>
      <v-tab value="capture" :prepend-icon="mdiFolderOutline">{{ t('settings.captureTab') }}</v-tab>
      <v-tab value="operators" :prepend-icon="mdiAccountGroupOutline">{{
        t('settings.operatorsTab')
      }}</v-tab>
    </v-tabs>
    <v-divider />

    <div v-if="settings.draft">
      <v-tabs-window v-model="tab">
        <v-tabs-window-item value="overlay" :inert="settings.saving">
          <OverlaySettings />
        </v-tabs-window-item>

        <v-tabs-window-item value="capture" class="pa-4">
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
          <v-select
            v-if="!live.isMacos"
            v-model="settings.draft.collectorMode"
            class="mt-4"
            :label="t('settings.collectorMode')"
            :hint="
              enhancedAvailable
                ? t('settings.collectorModeHint')
                : t('settings.enhancedUnavailableHint')
            "
            persistent-hint
            :error="enhancedBlocked"
            :items="collectorModeItems"
          />
          <v-text-field
            v-if="!live.isMacos && settings.draft.collectorMode !== 'readonly'"
            v-model="settings.draft.collectorPath"
            class="mt-4"
            :label="t('settings.collectorPath')"
            :placeholder="t('settings.collectorPathPlaceholder')"
            :hint="t('settings.collectorPathHint')"
            persistent-hint
          />
        </v-tabs-window-item>

        <v-tabs-window-item value="operators" class="pa-4">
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
    </div>
    <footer class="settings-footer">
      <SettingsIssue :tab="tab" class="mb-2" @open="tab = $event" />
      <div class="d-flex align-center flex-wrap ga-2">
        <v-btn
          v-if="tab === 'overlay' && settings.draft"
          :prepend-icon="mdiRestore"
          variant="text"
          color="primary"
          :disabled="settings.saving || settings.overlayAtDefaults"
          @click="restoreDefaults"
        >
          {{ t('settings.restoreDefaults') }}
        </v-btn>
        <v-btn
          v-if="tab === 'overlay' && settings.retryOverlayUndo"
          :disabled="settings.saving"
          @click="settings.retryOverlayUndo()"
        >
          {{ t('settings.retryUndo') }}
        </v-btn>
        <v-spacer />
        <span
          v-if="settings.draft"
          role="status"
          class="text-body-small"
          :class="settings.dirty ? 'text-primary' : 'text-medium-emphasis'"
        >
          <template v-if="settings.dirty">{{ t('settings.unsaved') }}</template>
          <template v-else-if="!settings.error && !settings.fieldError">{{
            t('settings.saved')
          }}</template>
        </span>
        <v-btn
          variant="text"
          :disabled="!settings.dirty || settings.saving"
          @click="settings.revert"
        >
          {{ t('settings.revert') }}
        </v-btn>
        <v-btn
          variant="flat"
          color="primary"
          :disabled="!settings.dirty || enhancedBlocked"
          :loading="settings.saving"
          @click="save"
        >
          {{ t('settings.save') }}
        </v-btn>
      </div>
    </footer>
  </section>
  <v-snackbar v-model="restored" location="top end" min-width="0" timeout="6000">
    {{ t('settings.defaultsSaved') }}
    <template #actions>
      <v-btn v-if="settings.canUndoOverlay" :disabled="settings.saving" @click="undoRestore">
        {{ t('settings.undo') }}
      </v-btn>
    </template>
  </v-snackbar>
</template>

<style scoped>
.settings-panel > .v-tabs {
  border-radius: 14px 14px 0 0;
}
.settings-footer {
  position: sticky;
  bottom: 0;
  z-index: 2;
  padding: 10px 14px;
  background: rgb(var(--v-theme-surface));
  border-top: 1px solid var(--card-border);
  border-radius: 0 0 14px 14px;
}
.settings-footer .v-btn {
  padding-inline: 12px;
}
</style>
