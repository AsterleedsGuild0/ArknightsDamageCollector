import { defineStore } from 'pinia';
import { computed, ref, watch } from 'vue';
import { type Language, type Settings, loadSettings, saveSettings } from '../api';
import { applyLanguage, errorText } from '../i18n';

/**
 * Saved settings plus the draft being edited; the overlay always starts from the saved file. The
 * language is the exception: it applies and is saved at once, leaving other edits unsaved.
 */
export const useSettingsStore = defineStore('settings', () => {
  const saved = ref<Settings | null>(null);
  const draft = ref<Settings | null>(null);
  const failure = ref<unknown>(null);
  const saving = ref(false);

  const dirty = computed(() => JSON.stringify(draft.value) !== JSON.stringify(saved.value));
  /** The last failure, in the current language. */
  const error = computed(() => (failure.value === null ? null : errorText(failure.value)));
  const language = computed<Language>(() => saved.value?.language ?? 'system');
  watch(language, applyLanguage, { immediate: true });

  async function load() {
    try {
      saved.value = await loadSettings();
      draft.value = { ...saved.value };
      failure.value = null;
    } catch (cause) {
      failure.value = cause;
    }
  }

  async function write(settings: Settings): Promise<boolean> {
    saving.value = true;
    try {
      await saveSettings(settings);
      saved.value = settings;
      failure.value = null;
      return true;
    } catch (cause) {
      failure.value = cause;
      return false;
    } finally {
      saving.value = false;
    }
  }

  function save(): Promise<boolean> {
    // Edits made while the file is written stay unsaved.
    return draft.value ? write({ ...draft.value }) : Promise.resolve(false);
  }

  async function setLanguage(next: Language): Promise<boolean> {
    if (!saved.value) return false;
    const written = await write({ ...saved.value, language: next });
    if (written && draft.value) draft.value.language = next;
    return written;
  }

  function revert() {
    if (saved.value) draft.value = { ...saved.value };
  }

  return { saved, draft, error, saving, dirty, language, load, save, setLanguage, revert };
});
