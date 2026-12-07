import { createI18n } from 'vue-i18n';
import { en as vuetifyEn, zhHans as vuetifyZhHans } from 'vuetify/locale';
import type { CommandError, Language } from './api';
import en from './locales/en';
import zhCN from './locales/zh-CN';

/** Languages with a translation; English is the fallback. */
export type Locale = Exclude<Language, 'system'>;

export const i18n = createI18n({
  legacy: false,
  locale: 'en' satisfies Locale,
  fallbackLocale: 'en' satisfies Locale,
  messages: {
    en: { ...en, $vuetify: vuetifyEn },
    'zh-CN': { ...zhCN, $vuetify: vuetifyZhHans },
  },
});

/**
 * The first translated language among `preferred` (BCP 47 tags, most preferred first), else
 * English. Chinese counts as Simplified unless its script is Hant or, without a script, its region
 * is TW, HK or MO. The overlay's `Lang::detect` applies the same rule.
 */
export function detectLocale(preferred: readonly string[]): Locale {
  for (const tag of preferred) {
    const [language, ...rest] = tag.toLowerCase().split(/[-_]/);
    if (language === 'en') return 'en';
    if (language === 'zh') {
      const script = rest.find((subtag) => subtag.length === 4);
      const traditional =
        script === undefined
          ? rest.some((subtag) => ['tw', 'hk', 'mo'].includes(subtag))
          : script === 'hant';
      if (!traditional) return 'zh-CN';
    }
  }
  return 'en';
}

/** Shows the app in `language`; `system` takes the WebView's preferred languages. */
export function applyLanguage(language: Language) {
  const locale = language === 'system' ? detectLocale(navigator.languages) : language;
  i18n.global.locale.value = locale;
  document.documentElement.lang = locale;
}

function isCommandError(error: unknown): error is CommandError {
  return (
    typeof error === 'object' &&
    error !== null &&
    'kind' in error &&
    typeof error.kind === 'string' &&
    error.kind in en.errors
  );
}

/** What a command rejected with, in the current language. */
export function errorText(error: unknown): string {
  if (isCommandError(error)) return i18n.global.t(`errors.${error.kind}`, error);
  return error instanceof Error ? error.message : String(error);
}
