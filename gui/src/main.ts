import { listen } from '@tauri-apps/api/event';
import { createPinia } from 'pinia';
import { createApp } from 'vue';
import App from './App.vue';
import type { LayoutFailure, LayoutNotice } from './api';
import { i18n, loadSystemLanguages } from './i18n';
import { vuetify } from './plugins/vuetify';
import { useSettingsStore } from './stores/settings';
import { useLiveStore } from './stores/live';

const pinia = createPinia();
const app = createApp(App).use(pinia).use(i18n).use(vuetify);
// Load the system and saved languages before the first render, so the window never shows another.
await loadSystemLanguages();
const settings = useSettingsStore(pinia);
app.onUnmount(
  await listen<LayoutNotice>('overlay-layout', ({ payload }) =>
    settings.applyLayout(payload.layout, payload.sequence),
  ),
);
app.onUnmount(
  await listen<LayoutFailure>('overlay-layout-error', ({ payload }) =>
    settings.layoutError(payload.error, payload.layout, payload.sequence),
  ),
);
app.onUnmount(
  await listen<number>('overlay-layout-started', ({ payload }) => settings.layoutStarted(payload)),
);
await settings.load();
await useLiveStore(pinia).load();
app.mount('#app');
