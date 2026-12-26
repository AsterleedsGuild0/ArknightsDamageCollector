import 'vuetify/styles';
import { useI18n } from 'vue-i18n';
import { createVuetify } from 'vuetify';
import { md3 } from 'vuetify/blueprints';
import { aliases, mdi } from 'vuetify/iconsets/mdi-svg';
import { createVueI18nAdapter } from 'vuetify/locale/adapters/vue-i18n';
import { i18n } from '../i18n';
import { materialThemes } from '../theme';

export const vuetify = createVuetify({
  blueprint: md3,
  icons: { defaultSet: 'mdi', aliases, sets: { mdi } },
  // Vuetify's own texts follow the app's language.
  locale: { adapter: createVueI18nAdapter({ i18n, useI18n }) },
  theme: { defaultTheme: 'system', themes: materialThemes('#3d5afe') },
});
