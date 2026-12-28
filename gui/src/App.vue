<script setup lang="ts">
import {
  mdiChartBar,
  mdiCog,
  mdiEyeOutline,
  mdiLightningBolt,
  mdiPlay,
  mdiPause,
  mdiTune,
  mdiCheck,
  mdiPulse,
} from '@mdi/js';
import type { CollectorKind, CollectorMode } from './api';
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useTheme } from 'vuetify';
import SessionMenu from './components/SessionMenu.vue';
import SessionAlerts from './components/SessionAlerts.vue';
import SettingsIssue from './components/SettingsIssue.vue';
import SettingsPage from './pages/SettingsPage.vue';
import LivePage from './pages/LivePage.vue';
import { sessionAction } from './liveControls';
import { useLiveStore } from './stores/live';
import { useOperatorsStore } from './stores/operators';
import { useOverlayStore } from './stores/overlay';
import { useSettingsStore } from './stores/settings';

const { t } = useI18n();
const theme = useTheme();
const live = useLiveStore();

const settingsOpen = ref(!live.nativeStats);
const settingsTab = ref<'overlay' | 'capture' | 'operators'>('overlay');
const workspace = ref<HTMLElement>();
const overlay = useOverlayStore();
const primary = computed(() => sessionAction(live, overlay.running));

function runPrimary() {
  const action = primary.value?.action;
  if (!action) return;
  if (action === 'start') return live.nativeStats ? live.start() : overlay.start();
  return live.action(action);
}

const statusColor = computed(() => {
  if (overlay.failed || overlay.error || live.error || live.snapshot.phase === 'error')
    return 'error';
  if (!live.nativeStats) return overlay.running ? 'primary' : undefined;
  if (live.snapshot.phase === 'live') return 'success';
  if (['paused', 'delayed', 'stalled'].includes(live.snapshot.phase)) return 'warning';
  return overlay.running ? 'primary' : undefined;
});
const statusText = computed(() => {
  if (!live.nativeStats) return overlay.label;
  if (!overlay.running && overlay.exit) return overlay.label;
  return live.label;
});

const settings = useSettingsStore();
const operators = useOperatorsStore();

const configuredMode = computed<CollectorMode>(
  () => settings.saved?.collectorMode ?? settings.draft?.collectorMode ?? 'readonly',
);
const activeCollectorKind = computed<CollectorKind | null>(() => {
  if (!overlay.running) return null;
  return live.snapshot.collectorKind ?? overlay.collectorKind;
});
const collectorBadgeText = computed(() => {
  if (activeCollectorKind.value) {
    return t(`settings.collectorKinds.${activeCollectorKind.value}`);
  }
  return t(`settings.collectorModesShort.${configuredMode.value}`);
});
const collectorBadgeIcon = computed(() => {
  const kind = activeCollectorKind.value;
  if (kind === 'readonly' || (!kind && configuredMode.value === 'readonly')) {
    return mdiEyeOutline;
  }
  return mdiLightningBolt;
});
const collectorBadgeColor = computed(() => {
  const kind = activeCollectorKind.value;
  if (!kind) return undefined;
  if (kind === 'nativeHook' || kind === 'hook') return 'success';
  if (kind === 'wineHook') return 'info';
  return 'secondary';
});
const collectorBadgeTitle = computed(() => {
  const configured = t(`settings.collectorModesShort.${configuredMode.value}`);
  if (activeCollectorKind.value) {
    const actual = t(`settings.collectorKinds.${activeCollectorKind.value}`);
    return `${t('settings.collectorActiveTooltip', { actual, configured })} · ${t('settings.collectorBadgeClickHint')}`;
  }
  return `${configured} · ${t('settings.collectorBadgeClickHint')}`;
});

function openSettings(tab: 'operators' | 'capture') {
  settingsTab.value = tab;
  settingsOpen.value = true;
}

watch(settingsOpen, () => {
  if (workspace.value) workspace.value.scrollTop = 0;
});

let timer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  if (live.nativeStats) void live.connect();
  else void overlay.refresh();
  // The overlay can exit on its own (game closed, collector failure); keep the status current.
  timer = setInterval(() => void overlay.refresh(), 1000);
  void operators.load().then(() => {
    if (settings.saved?.autoUpdateOperators) void operators.update();
  });
});
onUnmounted(() => {
  clearInterval(timer);
});
</script>

<template>
  <v-app>
    <div class="app-shell" :class="{ 'app-shell--dark': theme.global.current.value.dark }">
      <header class="topbar">
        <div class="toolbar-inner">
          <div class="brand">
            <v-icon :icon="mdiChartBar" color="primary" size="24" />
            <span>{{ t('app.title') }}</span>
          </div>
          <nav v-if="live.nativeStats" class="page-picker">
            <v-btn
              :prepend-icon="mdiPulse"
              size="small"
              variant="text"
              :aria-pressed="!settingsOpen"
              @click="settingsOpen = false"
              >{{ t('pages.live') }}</v-btn
            >
            <v-btn
              :prepend-icon="mdiCog"
              size="small"
              variant="text"
              :aria-pressed="settingsOpen"
              @click="settingsOpen = true"
              >{{ t('pages.settings') }}</v-btn
            >
          </nav>
          <span v-else class="font-weight-medium">{{ t('pages.settings') }}</span>

          <v-chip
            v-if="!live.isMacos"
            class="collector-mode-chip"
            size="small"
            variant="tonal"
            :color="collectorBadgeColor"
            :prepend-icon="collectorBadgeIcon"
            :title="collectorBadgeTitle"
            @click="openSettings('capture')"
          >
            {{ collectorBadgeText }}
          </v-chip>

          <v-chip
            class="session-status"
            :class="{ 'session-status--paired': !live.isMacos }"
            :title="statusText"
            :color="statusColor"
            size="small"
          >
            <span class="text-truncate">{{ statusText }}</span>
          </v-chip>
          <v-btn
            v-if="primary"
            size="small"
            :prepend-icon="primary.action === 'pause' ? mdiPause : mdiPlay"
            :variant="primary.action === 'start' ? 'flat' : 'tonal'"
            color="primary"
            :loading="overlay.busy || live.busy"
            :disabled="overlay.busy || live.busy"
            @click="runPrimary"
          >
            {{ t(primary.label) }}
          </v-btn>
          <v-btn
            size="small"
            :prepend-icon="overlay.editing ? mdiCheck : mdiTune"
            :variant="overlay.editing ? 'flat' : 'tonal'"
            color="primary"
            :aria-pressed="overlay.editing"
            :disabled="!overlay.running || overlay.busy || overlay.changingEdit"
            :loading="overlay.changingEdit"
            @click="overlay.setEdit(!overlay.editing)"
          >
            {{ t(overlay.editing ? 'control.done' : 'live.editOverlay') }}
          </v-btn>
          <SessionMenu />
        </div>
        <div v-if="overlay.editing" class="edit-hint bg-primary-container text-body-small">
          {{ t('control.editHint') }}
        </div>
      </header>

      <SessionAlerts />
      <SettingsIssue v-if="!settingsOpen" class="live-settings-issues" @open="openSettings" />
      <main ref="workspace" class="workspace">
        <v-container max-width="1120">
          <v-alert
            v-if="!settingsOpen && settings.dirty"
            type="info"
            variant="tonal"
            density="compact"
            class="mb-3"
          >
            {{ t('control.unsaved') }}
          </v-alert>
          <v-alert
            v-if="!settingsOpen && operators.skipped.length"
            type="warning"
            variant="tonal"
            density="compact"
            class="mb-3"
          >
            {{ t('operators.checkNames') }}
            <v-btn size="small" variant="text" @click="openSettings('operators')">{{
              t('settings.operatorsTab')
            }}</v-btn>
          </v-alert>
          <LivePage v-if="live.nativeStats" :active="!settingsOpen" />
          <KeepAlive>
            <SettingsPage v-if="settingsOpen" v-model:tab="settingsTab" />
          </KeepAlive>
        </v-container>
      </main>
    </div>
  </v-app>
</template>

<style scoped>
.app-shell {
  --card-border: rgba(var(--v-theme-outline-variant), 0.72);
  --card-shadow: 0 1px 3px rgba(15, 23, 42, 0.05), 0 4px 12px rgba(15, 23, 42, 0.03);
  display: flex;
  flex-direction: column;
  height: 100vh;
}
.app-shell--dark {
  --card-border: rgba(255, 255, 255, 0.09);
  --card-shadow: 0 2px 10px rgba(0, 0, 0, 0.24);
}
.topbar {
  border-bottom: 1px solid var(--card-border);
  background: rgb(var(--v-theme-surface));
}
.toolbar-inner,
.brand,
.page-picker {
  display: flex;
  align-items: center;
}
.toolbar-inner {
  max-width: 1120px;
  margin-inline: auto;
  padding: 10px 16px;
  gap: 6px;
}
.brand {
  gap: 8px;
  font-weight: 600;
  margin-right: 10px;
  white-space: nowrap;
}
.page-picker {
  background: rgb(var(--v-theme-surface-container));
  border-radius: 30px;
  padding: 3px;
  gap: 2px;
}
.page-picker .v-btn[aria-pressed='true'] {
  background: rgb(var(--v-theme-surface));
  color: rgb(var(--v-theme-primary));
  box-shadow: var(--card-shadow);
  font-weight: 600;
}
.collector-mode-chip {
  margin-left: auto;
  flex-shrink: 0;
  cursor: pointer;
}
.session-status {
  min-width: 0;
  margin-left: auto;
  flex-shrink: 1;
}
.session-status--paired {
  margin-left: 0;
}
.session-status :deep(.v-chip__content) {
  min-width: 0;
}
.edit-hint {
  padding: 6px 16px;
  text-align: center;
}
.live-settings-issues {
  flex: none;
  width: 100%;
  max-width: 1120px;
  margin-inline: auto;
  padding: 12px 16px 0;
}
.workspace {
  min-height: 0;
  flex: 1;
  overflow: auto;
  scroll-padding-block-end: 80px;
  scrollbar-gutter: stable;
}
.workspace :deep(.surface-card) {
  border-radius: 14px;
  background: rgb(var(--v-theme-surface));
  border: 1px solid var(--card-border);
  box-shadow: var(--card-shadow);
}
@media (max-width: 990px) {
  .brand:lang(en) span {
    display: none;
  }
}
@media (max-width: 920px) {
  .brand span {
    display: none;
  }
  .brand {
    margin-right: 0;
  }
}
@media (max-width: 800px) {
  .brand {
    display: none;
  }
  .toolbar-inner {
    padding-inline: 10px;
    gap: 4px;
  }
  .toolbar-inner .v-btn:not(.v-btn--icon) {
    padding-inline: 10px;
  }
}
@media (max-width: 780px) {
  .page-picker .v-btn :deep(.v-btn__prepend) {
    display: none;
  }
  .toolbar-inner .v-btn {
    font-size: 0.85rem;
  }
}
@media (max-width: 680px) {
  .toolbar-inner {
    flex-wrap: wrap;
  }
  .session-status {
    max-width: 40vw;
  }
}
</style>
