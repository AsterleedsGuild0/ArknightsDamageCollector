import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { type Settings, errorMessage, loadSettings, saveSettings } from '../api';

/** Saved settings plus the draft being edited; the overlay always starts from the saved file. */
export const useSettingsStore = defineStore('settings', () => {
  const saved = ref<Settings | null>(null);
  const draft = ref<Settings | null>(null);
  const error = ref<string | null>(null);
  const saving = ref(false);

  const dirty = computed(() => JSON.stringify(draft.value) !== JSON.stringify(saved.value));

  async function load() {
    try {
      saved.value = await loadSettings();
      draft.value = { ...saved.value };
      error.value = null;
    } catch (cause) {
      error.value = errorMessage(cause);
    }
  }

  async function save(): Promise<boolean> {
    if (!draft.value) return false;
    // Edits made while the file is written stay unsaved.
    const snapshot = { ...draft.value };
    saving.value = true;
    try {
      await saveSettings(snapshot);
      saved.value = snapshot;
      error.value = null;
      return true;
    } catch (cause) {
      error.value = errorMessage(cause);
      return false;
    } finally {
      saving.value = false;
    }
  }

  function revert() {
    if (saved.value) draft.value = { ...saved.value };
  }

  return { saved, draft, error, saving, dirty, load, save, revert };
});
