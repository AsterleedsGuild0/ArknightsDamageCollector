import { createPinia } from 'pinia';
import { createApp } from 'vue';
import App from './App.vue';
import { i18n } from './i18n';
import { vuetify } from './plugins/vuetify';
import { useSettingsStore } from './stores/settings';

const pinia = createPinia();
const app = createApp(App).use(pinia).use(i18n).use(vuetify);
// Load the saved language before the first render, so the window never shows another one.
await useSettingsStore(pinia).load();
app.mount('#app');
