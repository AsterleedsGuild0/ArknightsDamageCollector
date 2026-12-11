import { defineStore } from 'pinia';
import { computed, ref, toRaw, watch } from 'vue';
import { type Language, type Settings, loadSettings, saveSettings } from '../api';
import { applyLanguage, errorText } from '../i18n';
import { fillOverlay, positionedIds, type Layout, type OverlayConfig } from '../overlayConfig';

type DisplaySettings = Omit<Settings, 'overlay'> & { overlay: OverlayConfig };

/** Saved and draft have the same filled shape (including the eight palette slots). Compare
 * their values without depending on IPC object key order or serializing the form on each edit. */
function sameDisplay(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (left === null || right === null || typeof left !== 'object' || typeof right !== 'object')
    return false;
  const a = left as Record<string, unknown>;
  const b = right as Record<string, unknown>;
  for (const key in a) if (!sameDisplay(a[key], b[key])) return false;
  return true;
}

/**
 * Language changes and widget drags are saved without committing unrelated draft edits.
 */
export const useSettingsStore = defineStore('settings', () => {
  const saved = ref<DisplaySettings | null>(null);
  const draft = ref<DisplaySettings | null>(null);
  const failure = ref<unknown>(null);
  const layoutFailure = ref<unknown>(null);
  const saving = ref(false);

  const dirty = computed(() => !sameDisplay(draft.value, saved.value));
  /** The last failure, in the current language. */
  const error = computed(() => {
    const cause = failure.value ?? layoutFailure.value;
    return cause == null ? null : errorText(cause);
  });
  const language = computed<Language>(() => saved.value?.language ?? 'system');
  watch(language, applyLanguage, { immediate: true });

  function applyLayout(layout: Layout) {
    if (!saved.value || !draft.value) return;
    for (const id of positionedIds) {
      const coords = layout[id];
      if (!coords) continue;
      const current = saved.value.overlay.widgets[id];
      const form = draft.value.overlay.widgets[id];
      for (const key of ['x', 'y', 'scale'] as const) {
        const next = coords[key];
        if (next === undefined) continue;
        if (form[key] === current[key]) form[key] = next;
        current[key] = next;
      }
    }
    layoutFailure.value = null;
  }

  async function load() {
    try {
      const raw = await loadSettings();
      const settings = { ...raw, overlay: fillOverlay(raw.overlay) };
      saved.value = settings;
      draft.value = structuredClone(settings);
      failure.value = null;
    } catch (cause) {
      failure.value = cause;
    }
  }

  async function write(settings: DisplaySettings): Promise<boolean> {
    if (saving.value || !saved.value) return false;
    saving.value = true;
    try {
      // Keep a detached snapshot; edits made while the file is being written stay in the draft.
      const sent = structuredClone(toRaw(settings));
      const base: Layout = {};
      for (const id of positionedIds) {
        const { x, y, scale } = saved.value.overlay.widgets[id];
        base[id] = { x, y, scale };
      }
      await saveSettings(sent, base);
      // Layout comes only from the ordered overlay-layout events, even for form edits.
      // Replacing the save snapshot must not discard events delivered while it was in flight.
      const current = saved.value.overlay.widgets;
      for (const id of positionedIds) {
        const { x, y, scale } = current[id];
        Object.assign(sent.overlay.widgets[id], { x, y, scale });
      }
      saved.value = sent;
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
    return draft.value ? write(draft.value) : Promise.resolve(false);
  }

  async function setLanguage(next: Language): Promise<boolean> {
    if (!saved.value) return false;
    const written = await write({ ...toRaw(saved.value), language: next });
    if (written && draft.value) draft.value.language = next;
    return written;
  }

  function revert() {
    if (saved.value) draft.value = structuredClone(toRaw(saved.value));
  }

  return {
    saved,
    draft,
    error,
    saving,
    dirty,
    language,
    load,
    save,
    setLanguage,
    revert,
    applyLayout,
    layoutError: (cause: unknown) => {
      layoutFailure.value = cause;
    },
  };
});
