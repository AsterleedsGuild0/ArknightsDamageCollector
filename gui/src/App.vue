<script setup lang="ts">
import {
  mdiChartBar,
  mdiCog,
  mdiMenu,
  mdiPlayCircleOutline,
  mdiPulse,
  mdiThemeLightDark,
  mdiTranslate,
  mdiWeatherNight,
  mdiWeatherSunny,
} from '@mdi/js';
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useTheme } from 'vuetify';
import type { Language } from './api';
import ControlPage from './pages/ControlPage.vue';
import SettingsPage from './pages/SettingsPage.vue';
import LivePage from './pages/LivePage.vue';
import { useLiveStore, type LiveDisplayMode } from './stores/live';
import { useOperatorsStore } from './stores/operators';
import { useOverlayStore } from './stores/overlay';
import { useSettingsStore } from './stores/settings';

const { t } = useI18n();
const theme = useTheme();
const live = useLiveStore();

type ThemeMode = 'system' | 'light' | 'dark';
const THEME_STORAGE_KEY = 'adc-theme';
const themeModes: { value: ThemeMode; title: string; icon: string }[] = [
  { value: 'system', title: 'live.themeSystem', icon: mdiThemeLightDark },
  { value: 'light', title: 'live.themeLight', icon: mdiWeatherSunny },
  { value: 'dark', title: 'live.themeDark', icon: mdiWeatherNight },
];

function readSavedTheme(): ThemeMode {
  if (!live.nativeStats || typeof window === 'undefined') return 'system';
  try {
    const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'light' || saved === 'dark' || saved === 'system') return saved;
  } catch {
    // Ignore storage restrictions and follow system theme.
  }
  return 'system';
}

const themeMode = ref<ThemeMode>(readSavedTheme());
if (live.nativeStats && themeMode.value !== 'system') {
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

const displayModes: { value: LiveDisplayMode; label: string }[] = [
  { value: 'both', label: 'live.displayBoth' },
  { value: 'dps', label: 'live.displayDps' },
  { value: 'hps', label: 'live.displayHps' },
];

function changeDisplayMode(mode: LiveDisplayMode) {
  live.setDisplayMode(mode);
}

const pages = [
  { id: 'live', title: 'pages.live', icon: mdiPulse, component: LivePage },
  { id: 'control', title: 'pages.control', icon: mdiPlayCircleOutline, component: ControlPage },
  { id: 'settings', title: 'pages.settings', icon: mdiCog, component: SettingsPage },
] as const;
type PageId = (typeof pages)[number]['id'];

const visiblePages = computed(() => pages.filter((item) => item.id !== 'live' || live.nativeStats));
const current = ref<PageId>(live.nativeStats ? 'live' : 'control');
const narrowQuery =
  live.nativeStats && typeof window !== 'undefined'
    ? window.matchMedia('(max-width: 1040px)')
    : null;
const rail = ref(narrowQuery ? narrowQuery.matches : false);
const onNarrowChange = (event: MediaQueryListEvent) => {
  rail.value = event.matches;
};
const page = computed(
  () => pages.find((item) => item.id === current.value) ?? visiblePages.value[0],
);
const statusColor = computed(() => {
  if (!live.nativeStats) return overlay.running ? 'primary' : undefined;
  if (live.snapshot.phase === 'error') return 'error';
  if (live.snapshot.phase === 'live') return 'success';
  if (['paused', 'delayed', 'stalled'].includes(live.snapshot.phase)) return 'warning';
  return overlay.running ? 'primary' : undefined;
});

const overlay = useOverlayStore();
const settings = useSettingsStore();
const operators = useOperatorsStore();

/** Languages are named in their own language; only "Follow system" is translated. */
const languages: { value: Language; name?: string }[] = [
  { value: 'system' },
  { value: 'en', name: 'English' },
  { value: 'zh-CN', name: '简体中文' },
];
const languageFailed = ref(false);

async function changeLanguage(language: Language) {
  languageFailed.value = !(await settings.setLanguage(language));
}

let timer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  narrowQuery?.addEventListener('change', onNarrowChange);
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
  narrowQuery?.removeEventListener('change', onNarrowChange);
});
</script>

<template>
  <v-app>
    <v-navigation-drawer permanent :rail="rail">
      <v-list nav>
        <v-list-item
          :prepend-icon="mdiChartBar"
          :title="t('app.title')"
          :subtitle="t('app.subtitle')"
        />
      </v-list>
      <v-divider />
      <v-list nav>
        <v-list-item
          v-for="item in visiblePages"
          :key="item.id"
          :prepend-icon="item.icon"
          :title="t(item.title)"
          :active="item.id === current"
          color="primary"
          @click="current = item.id"
        />
      </v-list>
    </v-navigation-drawer>

    <v-app-bar>
      <template #prepend>
        <v-app-bar-nav-icon :icon="mdiMenu" @click="rail = !rail" />
      </template>
      <v-app-bar-title>{{ t(page.title) }}</v-app-bar-title>
      <template #append>
        <v-btn-toggle
          v-if="live.nativeStats && current === 'live'"
          :model-value="live.displayMode"
          mandatory
          density="compact"
          variant="outlined"
          color="primary"
          rounded="pill"
          class="mr-2 display-mode-toggle"
          :aria-label="t('live.displayMode')"
          @update:model-value="(val) => val && changeDisplayMode(val as LiveDisplayMode)"
        >
          <v-btn
            v-for="mode in displayModes"
            :key="mode.value"
            :value="mode.value"
            size="x-small"
            class="px-2"
          >
            {{ t(mode.label) }}
          </v-btn>
        </v-btn-toggle>
        <v-chip :color="statusColor" :size="live.nativeStats ? 'small' : undefined" class="mr-2">
          {{ live.nativeStats ? live.label : overlay.label }}
        </v-chip>
        <v-menu v-if="live.nativeStats" location="bottom end">
          <template #activator="{ props }">
            <v-btn v-bind="props" :icon="themeIcon" :title="t('live.theme')" class="mr-1" />
          </template>
          <v-list density="compact">
            <v-list-item
              v-for="item in themeModes"
              :key="item.value"
              :prepend-icon="item.icon"
              :title="t(item.title)"
              :active="themeMode === item.value"
              color="primary"
              @click="changeTheme(item.value)"
            />
          </v-list>
        </v-menu>
        <v-menu location="bottom end">
          <template #activator="{ props }">
            <v-btn
              v-bind="props"
              :icon="mdiTranslate"
              :title="t('app.language')"
              :disabled="!settings.saved || settings.saving"
              class="mr-2"
            />
          </template>
          <v-list density="compact">
            <v-list-item
              v-for="item in languages"
              :key="item.value"
              :title="item.name ?? t('language.system')"
              :active="settings.language === item.value"
              color="primary"
              @click="changeLanguage(item.value)"
            />
          </v-list>
        </v-menu>
      </template>
    </v-app-bar>

    <v-main>
      <v-container :max-width="live.nativeStats && current === 'live' ? 1120 : 880">
        <component :is="page.component" />
      </v-container>
    </v-main>

    <v-snackbar v-model="languageFailed" color="error">{{ settings.error }}</v-snackbar>
  </v-app>
</template>

<style scoped>
.display-mode-toggle {
  height: 28px !important;
}

.display-mode-toggle :deep(.v-btn) {
  height: 28px !important;
  font-size: 0.72rem;
  font-weight: 500;
  letter-spacing: 0;
  text-transform: none;
}
</style>
