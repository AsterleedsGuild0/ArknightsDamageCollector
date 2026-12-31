import { defineStore } from 'pinia';
import { computed, ref, shallowReactive, shallowRef, toRaw, watch } from 'vue';
import {
  type Language,
  type Settings,
  type LayoutNotice,
  loadSettings,
  saveSettings,
} from '../api';
import { applyLanguage, errorText } from '../i18n';
import {
  fillOverlay,
  layoutKeys,
  overlayDefaults,
  positionedIds,
  widgetLayout,
  type Layout,
  type OverlayConfig,
} from '../overlayConfig';
import { useLiveStore } from './live';
import { useOverlayStore } from './overlay';

type DisplaySettings = Omit<Settings, 'overlay'> & { overlay: OverlayConfig };
type Restore =
  | { scope: 'positions' }
  | { scope: 'overlay'; undo?: { id: number; form: OverlayConfig; saved: OverlayConfig } };
const positionKeys = ['x', 'y', 'dock', 'dockY'] as const;

/** Compare the fields present in left, independent of IPC key order. The two
 * display models have the same filled shape. A layout notice is a partial patch. */
function matchesFields(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (left === null || right === null || typeof left !== 'object' || typeof right !== 'object')
    return false;
  const a = left as Record<string, unknown>;
  const b = right as Record<string, unknown>;
  for (const key in a) if (!matchesFields(a[key], b[key])) return false;
  return true;
}

/**
 * Language changes and widget drags are saved without committing unrelated draft edits.
 */
export const useSettingsStore = defineStore('settings', () => {
  const saved = ref<DisplaySettings | null>(null);
  const draft = ref<DisplaySettings | null>(null);
  const failure = ref<unknown>(null);
  // Keep one result per widget coordinate. A newer dock or language save
  // cannot acknowledge an outstanding scale failure. At most 15 entries.
  const outcomes = shallowReactive(new Map<string, { sequence: number; cause: unknown }>());
  const startedThrough = ref(0);
  const saving = ref(false);

  const dirty = computed(() => !matchesFields(draft.value, saved.value));
  const overlayAtDefaults = computed(
    () =>
      matchesFields(saved.value?.overlay, overlayDefaults) &&
      matchesFields(draft.value?.overlay, overlayDefaults),
  );
  // Keep failed undo with its reset, so navigation cannot lose it and a
  // newer layout cannot revive it. Never persist the draft to disk.
  const reset = shallowRef<{ sequence: number; retry?: () => Promise<boolean> } | null>(null);
  const canUndoOverlay = computed(() => reset.value !== null && overlayAtDefaults.value);
  const retryOverlayUndo = computed(() => (canUndoOverlay.value ? reset.value?.retry : undefined));
  // A field error belongs to the exact value submitted, even if the user
  // edits it before the reply. Keep unrelated write failures separately.
  const rejected = shallowRef<{
    field: 'outputDir' | 'collectorPath' | 'operatorsUrl';
    value: string;
    collectorMode?: Settings['collectorMode'];
    cause: unknown;
  } | null>(null);
  const invalidTab = computed(() => {
    const issue = rejected.value;
    if (!issue) return null;
    const { field, value, collectorMode } = issue;
    if (
      collectorMode !== undefined &&
      draft.value?.collectorMode !== collectorMode &&
      saved.value?.collectorMode !== collectorMode
    ) {
      return null;
    }
    // Position resets and language changes submit saved values, not the draft.
    if (draft.value?.[field] !== value && saved.value?.[field] !== value) return null;
    return field === 'operatorsUrl' ? 'operators' : 'capture';
  });
  // A write using saved settings can fail or miss the running overlay
  // while an unrelated field in the draft still needs correction.
  const fieldError = computed(() =>
    invalidTab.value && rejected.value ? errorText(rejected.value.cause) : null,
  );
  const error = computed(() => {
    if (failure.value != null) return errorText(failure.value);
    let latest = startedThrough.value;
    let message = null;
    for (const { sequence, cause } of outcomes.values()) {
      if (cause != null && sequence > latest) {
        latest = sequence;
        message = errorText(cause);
      }
    }
    return message;
  });
  const language = computed<Language>(() => saved.value?.language ?? 'system');
  watch(language, applyLanguage, { immediate: true });

  // A save result and drag events use separate IPC routes. The result already
  // covers earlier events. Replay only drags committed after the save.
  let savedThrough = 0;
  // A drag and a zoom are partial updates. A newer scale says nothing about
  // an earlier change to the dock, even on the same widget.
  const fieldSequence = new Map<string, number>();
  const pending: LayoutNotice[] = [];

  function layoutStarted(sequence: number) {
    startedThrough.value = Math.max(startedThrough.value, sequence);
  }

  function noteLayout(layout: Layout, sequence: number, cause: unknown = null) {
    if (sequence <= startedThrough.value) return;
    for (const id of positionedIds) {
      const coords = layout[id];
      if (!coords) continue;
      for (const key of layoutKeys) {
        if (coords[key] === undefined) continue;
        const field = id + '.' + key;
        if (sequence > (outcomes.get(field)?.sequence ?? 0))
          outcomes.set(field, { sequence, cause });
      }
    }
  }

  function applyLayout(layout: Layout, sequence: number) {
    noteLayout(layout, sequence);
    // A post-reset drag consumes Undo even if a later event (or save
    // receipt) has already put the same fields back at their defaults.
    if (
      reset.value !== null &&
      sequence > reset.value.sequence &&
      !matchesFields(layout, overlayDefaults.widgets)
    )
      reset.value = null;
    if (sequence <= savedThrough) return;
    if (saving.value) {
      pending.push({ layout, sequence });
      return;
    }
    mergeLayout(layout, sequence);
  }

  function mergeLayout(layout: Layout, sequence?: number) {
    if (!saved.value || !draft.value) return;
    for (const id of positionedIds) {
      const coords = layout[id];
      if (!coords) continue;
      const current = saved.value.overlay.widgets[id];
      const form = draft.value.overlay.widgets[id];
      for (const key of layoutKeys) {
        const next = coords[key];
        if (next === undefined) continue;
        if (sequence !== undefined) {
          const field = id + '.' + key;
          if (sequence <= (fieldSequence.get(field) ?? savedThrough)) continue;
          fieldSequence.set(field, sequence);
        }
        if (form[key] === current[key]) form[key] = next;
        current[key] = next;
      }
    }
  }

  async function load() {
    rejected.value = null;
    try {
      const raw = await loadSettings();
      const settings = { ...raw, overlay: fillOverlay(raw.overlay) };
      reset.value = null;
      saved.value = settings;
      draft.value = structuredClone(settings);
      failure.value = null;
    } catch (cause) {
      failure.value = cause;
    }
  }

  async function write(settings: DisplaySettings, restore?: Restore) {
    if (saving.value || !saved.value) return false;
    saving.value = true;
    let sent: Settings | undefined;
    try {
      // Keep a detached snapshot; edits made while the file is being written stay in the draft.
      const form = structuredClone(toRaw(settings));
      sent = form;
      const current = saved.value.overlay.widgets;
      const base: Layout = {};
      // Omit the fields being reset from the comparison base so a late drag cannot
      // undo the reset, even when a value was already at its default in the GUI.
      for (const id of positionedIds) {
        if (restore?.scope === 'positions') {
          base[id] = { scale: current[id].scale };
          for (const key of positionKeys) {
            form.overlay.widgets[id][key] = overlayDefaults.widgets[id][key];
          }
        } else if (!restore) base[id] = widgetLayout(current[id]);
      }
      const { isMacos } = useLiveStore();
      if (isMacos) {
        delete sent.overlay.sampleHz;
        delete sent.overlay.cameraHz;
        delete sent.overlay.refreshHz;
        delete sent.overlay.recordCaptures;
      }
      const undo = restore?.scope === 'overlay' ? restore.undo : undefined;
      const result = await saveSettings(sent, base, restore?.scope, undo?.id);
      savedThrough = result.sequence;
      fieldSequence.clear();
      const overlay = fillOverlay(result.settings.overlay);
      if (restore?.scope === 'overlay' && draft.value) {
        const form = structuredClone(undo?.form ?? overlay);
        // Only clean fields follow a drag committed before the reset but
        // reported late. Unsaved edits may themselves equal the defaults.
        if (undo) {
          for (const id of positionedIds) {
            for (const key of layoutKeys) {
              if (form.widgets[id][key] === undo.saved.widgets[id][key])
                form.widgets[id][key] = overlay.widgets[id][key];
            }
          }
        }
        draft.value.overlay = form;
      } else {
        const layout: Layout = {};
        for (const id of positionedIds) {
          layout[id] = widgetLayout(overlay.widgets[id]);
          if (restore?.scope === 'positions' && draft.value) {
            for (const key of positionKeys)
              draft.value.overlay.widgets[id][key] = overlay.widgets[id][key];
          }
        }
        mergeLayout(layout);
      }
      if (isMacos && draft.value) {
        // A file copied from Windows can have settings that macOS cannot edit.
        // Follow the receipt for those fields, including on reset or undo.
        const { sampleHz, cameraHz, refreshHz, recordCaptures } = overlay;
        Object.assign(draft.value.overlay, { sampleHz, cameraHz, refreshHz, recordCaptures });
      }
      saved.value = { ...result.settings, overlay };
      if (restore?.scope === 'overlay') reset.value = undo ? null : { sequence: result.sequence };
      else if (!matchesFields(overlay, overlayDefaults)) reset.value = null;
      if (!result.deliveryError) noteLayout(result.layout, result.sequence);
      if (settings === draft.value) rejected.value = null;
      failure.value = result.deliveryError;
      return result;
    } catch (cause) {
      const kind = cause && typeof cause === 'object' && 'kind' in cause ? cause.kind : null;
      if (
        sent &&
        (kind === 'relativeCaptureDir' ||
          kind === 'relativeCollectorPath' ||
          kind === 'collectorMissing' ||
          kind === 'operatorsUrl')
      ) {
        const field =
          kind === 'relativeCaptureDir'
            ? 'outputDir'
            : kind === 'relativeCollectorPath' || kind === 'collectorMissing'
              ? 'collectorPath'
              : 'operatorsUrl';
        rejected.value = {
          field,
          value: sent[field],
          collectorMode: kind === 'collectorMissing' ? sent.collectorMode : undefined,
          cause,
        };
        return false;
      }
      // A disk change may be detected before its layout notice reaches us.
      if (kind === 'overlayChanged') reset.value = null;
      if (settings === draft.value) rejected.value = null;
      failure.value = cause;
      return false;
    } finally {
      saving.value = false;
      for (const event of pending.splice(0)) applyLayout(event.layout, event.sequence);
    }
  }

  async function save(): Promise<boolean> {
    const prevMode = saved.value?.collectorMode;
    const prevPath = saved.value?.collectorPath;
    const result = draft.value && (await write(draft.value));
    const ok = !!result && !result.deliveryError;
    if (ok && result) {
      const collectorChanged =
        prevMode !== result.settings.collectorMode || prevPath !== result.settings.collectorPath;
      const overlay = useOverlayStore();
      if (collectorChanged && overlay.running && !overlay.busy) {
        await overlay.restart();
      }
    }
    return ok;
  }

  async function restorePositions() {
    const result = saved.value && (await write(saved.value, { scope: 'positions' }));
    return !!result && !result.deliveryError;
  }

  async function restoreOverlayDefaults() {
    if (!saved.value || !draft.value || saving.value) return;
    const previous = structuredClone(toRaw(saved.value.overlay));
    const form = structuredClone(toRaw(draft.value.overlay));
    const result = await write(
      { ...toRaw(saved.value), overlay: overlayDefaults },
      { scope: 'overlay' },
    );
    if (!result) return;
    const { sequence } = result;
    return async function undo() {
      if (
        !saved.value ||
        saving.value ||
        !canUndoOverlay.value ||
        reset.value?.sequence !== sequence
      )
        return false;
      const committed = await write(saved.value, {
        scope: 'overlay',
        undo: { id: sequence, form, saved: previous },
      });
      // A write can be superseded by a drag or rejected as stale. Delivery
      // errors after a successful disk write have already consumed Undo.
      if (!committed && reset.value?.sequence === sequence) reset.value = { sequence, retry: undo };
      return !!committed;
    };
  }

  async function setLanguage(next: Language): Promise<boolean> {
    if (!saved.value) return false;
    const result = await write({ ...toRaw(saved.value), language: next });
    if (result && draft.value) draft.value.language = next;
    return !!result && !result.deliveryError;
  }

  function revert() {
    if (saved.value) draft.value = structuredClone(toRaw(saved.value));
    rejected.value = null;
  }

  return {
    saved,
    draft,
    error,
    fieldError,
    invalidTab,
    saving,
    dirty,
    overlayAtDefaults,
    canUndoOverlay,
    retryOverlayUndo,
    language,
    load,
    save,
    restorePositions,
    restoreOverlayDefaults,
    setLanguage,
    revert,
    applyLayout,
    layoutStarted,
    layoutError: (cause: unknown, layout: Layout, sequence: number) =>
      noteLayout(layout, sequence, cause),
  };
});
