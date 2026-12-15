<script setup lang="ts">
import {
  mdiDotsHorizontal,
  mdiOpenInNew,
  mdiRestore,
  mdiStop,
  mdiThemeLightDark,
  mdiTranslate,
  mdiWeatherNight,
  mdiWeatherSunny,
} from '@mdi/js';
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useTheme } from 'vuetify';
import type { Language } from '../api';
import { useLiveStore } from '../stores/live';
import { useOverlayStore } from '../stores/overlay';
import { useSettingsStore } from '../stores/settings';

const { t } = useI18n();
const theme = useTheme();
const live = useLiveStore();
const overlay = useOverlayStore();
const settings = useSettingsStore();
const positionsRestored = ref(false);
const confirmStop = ref(false);
const menuSections = ref<string[]>([]);

type ThemeMode = 'system' | 'light' | 'dark';
const THEME_STORAGE_KEY = 'adc-theme';
const themeModes: { value: ThemeMode; title: string; icon: string }[] = [
  { value: 'system', title: 'live.themeSystem', icon: mdiThemeLightDark },
  { value: 'light', title: 'live.themeLight', icon: mdiWeatherSunny },
  { value: 'dark', title: 'live.themeDark', icon: mdiWeatherNight },
];

function readSavedTheme(): ThemeMode {
  if (typeof window === 'undefined') return 'system';
  try {
    const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'light' || saved === 'dark' || saved === 'system') return saved;
  } catch {
    // Ignore storage restrictions and follow system theme.
  }
  return 'system';
}

const themeMode = ref<ThemeMode>(readSavedTheme());
if (themeMode.value !== 'system') {
  void theme.change(themeMode.value);
}

const themeIcon = computed(() => {
  if (themeMode.value === 'light') return mdiWeatherSunny;
  if (themeMode.value === 'dark') return mdiWeatherNight;
  return mdiThemeLightDark;
});

function changeTheme(mode: ThemeMode) {
  themeMode.value = mode;
  void theme.change(mode);
  try {
    window.localStorage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // Ignore storage restrictions.
  }
}

/** Languages are named in their own language; only "Follow system" is translated. */
const languages: { value: Language; name?: string }[] = [
  { value: 'system' },
  { value: 'en', name: 'English' },
  { value: 'zh-CN', name: '简体中文' },
];

async function restorePositions() {
  positionsRestored.value = await settings.restorePositions();
}

function stop() {
  confirmStop.value = false;
  if (overlay.running) void overlay.stop();
}

watch(
  () => overlay.running,
  (running) => {
    if (!running) confirmStop.value = false;
  },
);
</script>

<template>
  <!-- Reserve the longest localized label while the menu is closing. -->
  <v-menu location="bottom end" width="292" @update:model-value="menuSections = []">
    <template #activator="{ props }">
      <v-btn
        v-bind="props"
        :icon="mdiDotsHorizontal"
        size="small"
        variant="text"
        :aria-label="t('control.more')"
        :title="t('control.more')"
      />
    </template>
    <v-list v-model:opened="menuSections" density="compact" open-strategy="single">
      <v-list-item
        v-if="live.nativeStats"
        :prepend-icon="mdiOpenInNew"
        :disabled="!overlay.running || live.busy || overlay.busy"
        :title="t('live.showGame')"
        @click="live.action('showGame')"
      />
      <v-list-item
        :prepend-icon="mdiRestore"
        :title="t('control.restorePositions')"
        :disabled="!settings.saved || settings.saving"
        @click="restorePositions"
      />
      <v-divider class="my-1" />
      <v-list-group value="theme">
        <template #activator="{ props }">
          <v-list-item
            v-bind="props"
            :prepend-icon="themeIcon"
            :title="t('live.theme')"
            @click.stop
          />
        </template>
        <v-list-item
          v-for="item in themeModes"
          :key="item.value"
          :prepend-icon="item.icon"
          :title="t(item.title)"
          :active="themeMode === item.value"
          color="primary"
          @click="changeTheme(item.value)"
        />
      </v-list-group>
      <v-list-group value="language">
        <template #activator="{ props }">
          <v-list-item
            v-bind="props"
            :prepend-icon="mdiTranslate"
            :title="t('app.language')"
            :disabled="!settings.saved || settings.saving"
            @click.stop
          />
        </template>
        <v-list-item
          v-for="item in languages"
          :key="item.value"
          :title="item.name ?? t('language.system')"
          :active="settings.language === item.value"
          :disabled="!settings.saved || settings.saving"
          color="primary"
          @click="settings.setLanguage(item.value)"
        />
      </v-list-group>
      <v-divider class="my-1" />
      <v-list-item
        class="text-error"
        :prepend-icon="mdiStop"
        :title="t('control.stop')"
        :disabled="!overlay.running || overlay.busy || overlay.changingEdit || live.busy"
        @click="confirmStop = true"
      />
    </v-list>
  </v-menu>
  <v-dialog v-model="confirmStop" max-width="420">
    <v-card :title="t('control.stop')" :text="t('control.stopHint')">
      <v-card-actions>
        <v-spacer />
        <v-btn @click="confirmStop = false">{{ t('control.cancel') }}</v-btn>
        <v-btn
          color="error"
          variant="flat"
          :disabled="!overlay.running || overlay.busy"
          @click="stop"
          >{{ t('control.confirmStop') }}</v-btn
        >
      </v-card-actions>
    </v-card>
  </v-dialog>
  <v-snackbar v-model="positionsRestored" location="top" timeout="2400">
    {{ t('control.positionsRestored') }}
  </v-snackbar>
</template>
