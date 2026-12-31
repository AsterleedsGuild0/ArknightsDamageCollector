import { expect, mock, test } from 'bun:test';
import { createPinia, setActivePinia } from 'pinia';
import { nextTick, ref } from 'vue';
import { linePath, smoothingBucket } from '../src/linePath';
import {
  operatorLines,
  rowHealingShare,
  sessionAction,
  useLiveSorting,
  useRetention,
} from '../src/liveControls';
import {
  dockModes,
  fillOverlay,
  layoutKeys,
  overlayDefaults,
  positionedIds,
  widgetLayout,
} from '../src/overlayConfig';

let platform;
let deliver;
let readStatus;
let starts;
let startFailure;
let onSave;
let savedOperators;
mock.module('@tauri-apps/api/core', () => ({
  Channel: class {
    constructor(callback) {
      this.onmessage = callback;
    }
  },
  invoke: async (command, args) => {
    // Tauri serializes the command before the asynchronous layout event is delivered.
    if (command === 'save_settings') return onSave(structuredClone(args));
    if (command === 'save_operators') return savedOperators;
    if (command === 'runtime_capabilities')
      return { nativeStats: true, autoStart: platform === 'macos', platform };
    if (command === 'subscribe_live') deliver = args.onEvent.onmessage;
    if (command === 'overlay_status') return readStatus?.() ?? { state: 'stopped' };
    if (command === 'start_overlay') {
      starts++;
      if (startFailure) throw startFailure;
    }
  },
}));
const { useLiveStore } = await import('../src/stores/live');
const { useSettingsStore } = await import('../src/stores/settings');
const { useOperatorsStore } = await import('../src/stores/operators');
const { reportText } = await import('../src/report');
const { useOverlayStore } = await import('../src/stores/overlay');
const { i18n, errorText } = await import('../src/i18n');

test('docking is off for legacy layouts and omits operator labels', () => {
  const { widgets } = fillOverlay({
    widgets: {
      meter: { x: 0.3, y: 0.6, scale: 1.5 },
      curve: { dock: 8, dockY: 2 },
      status: { dock: dockModes.auto, dockY: 0 },
      heads: { dock: dockModes.left },
    },
  });
  expect(widgetLayout(widgets.meter)).toEqual({ x: 0.3, y: 0.6, scale: 1.5, dock: 0, dockY: -1 });
  expect(widgets.curve.dock).toBe(dockModes.inside);
  expect(widgets.curve.dockY).toBe(-1);
  expect(widgets.status.dock).toBe(dockModes.auto);
  expect(widgets.status.dockY).toBe(0);
  expect(widgets.heads).not.toHaveProperty('dock');
  const invalid = fillOverlay({ widgets: { meter: { x: NaN, scale: Infinity } } });
  expect(invalid.widgets.meter.x).toBe(0.01);
  expect(invalid.widgets.meter.scale).toBe(1);
});

function freshSettings(overlay = {}) {
  setActivePinia(createPinia());
  // The immediate language watcher sets the root element's language on store creation.
  const document = globalThis.document;
  let settings;
  try {
    globalThis.document ??= { documentElement: {} };
    settings = useSettingsStore();
  } finally {
    if (!document) delete globalThis.document;
  }
  const initial = {
    language: 'system',
    overlay: fillOverlay(overlay),
    outputDir: '/captures',
    collectorMode: 'auto',
    collectorPath: '',
    autoUpdateOperators: false,
    operatorsUrl: '',
  };
  settings.saved = initial;
  settings.draft = structuredClone(initial);
  return settings;
}

test('a successful name update replaces fallback metadata and clears old read errors', async () => {
  const fetch = globalThis.fetch;
  try {
    globalThis.fetch = async () => new Response('{"chars":{"char_a":{"name":"A"}}}');
    for (const changed of [true, false]) {
      freshSettings();
      const operators = useOperatorsStore();
      operators.table = { origin: 'bundled', count: 2, modified: 0 };
      operators.skipped = [{ path: 'operators.json', error: { kind: 'noOperators' } }];
      operators.failure = { kind: 'noOperators' };
      savedOperators = { changed, table: { origin: 'downloaded', count: 1, modified: 100 } };
      await operators.update();
      expect(operators.table).toEqual(savedOperators.table);
      expect(operators.outcome.kind).toBe(changed ? 'updated' : 'upToDate');
      expect(operators.skipped).toEqual([]);
      expect(operators.failure).toBeNull();
    }
  } finally {
    globalThis.fetch = fetch;
    savedOperators = undefined;
  }
});

test('validation failures lead to the affected tab and disappear when the draft is discarded', async () => {
  for (const [kind, field, tab] of [
    ['relativeCaptureDir', 'outputDir', 'capture'],
    ['relativeCollectorPath', 'collectorPath', 'capture'],
    ['operatorsUrl', 'operatorsUrl', 'operators'],
  ]) {
    const settings = freshSettings();
    settings.draft[field] = 'relative';
    onSave = () => {
      throw { kind };
    };
    expect(await settings.save()).toBe(false);
    expect(settings.invalidTab).toBe(tab);
    expect(settings.fieldError).toBe(errorText({ kind }));
    expect(settings.error).toBeNull();
    settings.revert();
    expect(settings.invalidTab).toBeNull();
    expect(settings.fieldError).toBeNull();
    expect(settings.error).toBeNull();
    expect(settings.dirty).toBe(false);
  }
});

for (const [kind, field, tab] of [
  ['relativeCaptureDir', 'outputDir', 'capture'],
  ['relativeCollectorPath', 'collectorPath', 'capture'],
  ['operatorsUrl', 'operatorsUrl', 'operators'],
]) {
  test(kind + ' tracks only the rejected value when the field is undone', async () => {
    const settings = freshSettings();
    const original = settings.saved[field];
    settings.draft[field] = 'invalid';
    onSave = () => {
      throw { kind };
    };
    expect(await settings.save()).toBe(false);
    settings.draft.overlay.keepSeconds = 60;
    expect(settings.invalidTab).toBe(tab);
    expect(settings.fieldError).toBe(errorText({ kind }));
    settings.draft[field] = original;
    expect(settings.dirty).toBe(true);
    expect(settings.fieldError).toBeNull();
    expect(settings.error).toBeNull();
    expect(settings.invalidTab).toBeNull();
    settings.draft.overlay.keepSeconds = settings.saved.overlay.keepSeconds;
    expect(settings.dirty).toBe(false);
    expect(settings.error).toBeNull();
    settings.draft[field] =
      field === 'operatorsUrl' ? 'https://example.org/' : '/other';
    expect(settings.invalidTab).toBeNull();
  });
}

test('an action using invalid saved settings still reports the failure with a corrected draft', async () => {
  const settings = freshSettings();
  // Loading an existing file does not run native validation.
  settings.saved.outputDir = 'relative';
  settings.draft.outputDir = '/corrected';
  onSave = () => {
    throw { kind: 'relativeCaptureDir' };
  };
  expect(await settings.restorePositions()).toBe(false);
  expect(settings.invalidTab).toBe('capture');
  expect(settings.fieldError).toBe(errorText({ kind: 'relativeCaptureDir' }));
  onSave = (args) => receipt(args, 1);
  expect(await settings.save()).toBe(true);
  expect(settings.fieldError).toBeNull();
  expect(settings.error).toBeNull();
  expect(settings.invalidTab).toBeNull();
});

test('an undone field ignores late validation without clearing an outstanding disk failure', async () => {
  const settings = freshSettings();
  settings.draft.outputDir = '/pending';
  onSave = () => {
    throw { kind: 'writeSettings', path: 'settings.json', detail: 'disk full' };
  };
  await settings.save();
  const validation = Promise.withResolvers();
  onSave = () => validation.promise;
  settings.draft.outputDir = 'relative';
  const pending = settings.save();
  settings.draft.outputDir = settings.saved.outputDir;
  validation.reject({ kind: 'relativeCaptureDir' });
  expect(await pending).toBe(false);
  expect(settings.invalidTab).toBeNull();
  expect(settings.error).toContain('disk full');
  expect(settings.dirty).toBe(false);
});

test('discarding a draft does not hide a disk failure', async () => {
  const settings = freshSettings();
  settings.draft.outputDir = '/pending';
  onSave = () => {
    throw { kind: 'writeSettings', path: 'settings.json', detail: 'disk full' };
  };
  expect(await settings.save()).toBe(false);
  settings.revert();
  expect(settings.invalidTab).toBeNull();
  expect(settings.error).toContain('disk full');
});

test('a drag updates saved docking without overwriting pending edits', () => {
  const settings = freshSettings();
  settings.applyLayout({ meter: { dock: dockModes.right, dockY: 0.6 } }, 1);
  expect(settings.dirty).toBe(false);
  settings.draft.overlay.widgets.meter.dock = dockModes.auto;
  settings.applyLayout({ meter: { dock: dockModes.inside, x: 0.7 } }, 2);
  expect(settings.saved.overlay.widgets.meter.dock).toBe(dockModes.inside);
  expect(settings.draft.overlay.widgets.meter.dock).toBe(dockModes.auto);
  expect(settings.draft.overlay.widgets.meter.x).toBe(0.7);
  expect(settings.dirty).toBe(true);
});

const customized = {
  keepSeconds: 180,
  sampleHz: 75,
  cameraHz: 90,
  refreshHz: 40,
  recordCaptures: true,
  widgets: {
    meter: {
      x: 0.43,
      y: 0.5,
      scale: 1.8,
      dock: 1,
      dockY: 0.6,
      maxRows: 17,
      columns: { hps: true },
    },
    status: { x: 0.12, dock: 2, opacity: 0.4, text: { size: 32 } },
    curve: { dock: 3, width: 600, dualAxis: true, enabled: true },
    heads: { enabled: true, offsetY: 31, scale: 1.6 },
  },
};

function receipt(args, sequence, overlay = args.settings.overlay, deliveryError = null) {
  return { sequence, settings: { ...args.settings, overlay }, layout: {}, deliveryError };
}

test('legacy settings save independent rates and require an opt-in for recording', async () => {
  const store = freshSettings({ keepSeconds: 90 });
  const defaults = { sampleHz: 20, cameraHz: 60, refreshHz: 25, recordCaptures: false };
  expect(store.draft.overlay).toMatchObject(defaults);
  store.draft.overlay.sampleHz = 100;
  store.draft.overlay.cameraHz = 72;
  store.draft.overlay.refreshHz = 1;
  store.draft.overlay.recordCaptures = true;
  expect(store.saved.overlay).toMatchObject(defaults);
  onSave = (args) => receipt(args, 1);
  expect(await store.save()).toBe(true);
  expect(store.saved.overlay).toMatchObject({
    sampleHz: 100,
    cameraHz: 72,
    refreshHz: 1,
    recordCaptures: true,
    keepSeconds: 90,
  });
  expect(store.dirty).toBe(false);
});

test('sampling and redraw controls normalize hand-edited values to whole Hz within range', () => {
  expect(fillOverlay({ sampleHz: -1, cameraHz: 0, refreshHz: 101 })).toMatchObject({
    sampleHz: 1,
    cameraHz: 1,
    refreshHz: 100,
  });
  expect(fillOverlay({ sampleHz: 20.8, cameraHz: 89.6, refreshHz: 30.2 })).toMatchObject({
    sampleHz: 21,
    cameraHz: 90,
    refreshHz: 30,
  });
  expect(fillOverlay({ cameraHz: 120 }).cameraHz).toBe(100);
  const invalid = { sampleHz: '75', cameraHz: '80', refreshHz: null, recordCaptures: 'true' };
  expect(fillOverlay(invalid)).toMatchObject({
    sampleHz: 20,
    cameraHz: 60,
    refreshHz: 25,
    recordCaptures: false,
  });
});

test('saving macOS settings clears hidden imported capture options without leaving a dirty draft', async () => {
  const store = freshSettings({ sampleHz: 75, cameraHz: 90, refreshHz: 40, recordCaptures: true });
  useLiveStore().platform = 'macos';
  store.draft.overlay.keepSeconds = 60;
  let submitted;
  onSave = (args) => {
    submitted = args.settings.overlay;
    return receipt(args, 1);
  };
  expect(await store.save()).toBe(true);
  expect(submitted).not.toHaveProperty('sampleHz');
  expect(submitted).not.toHaveProperty('cameraHz');
  expect(submitted).not.toHaveProperty('refreshHz');
  expect(submitted).not.toHaveProperty('recordCaptures');
  expect(store.dirty).toBe(false);
});

for (const [action, run] of [
  ['language change', (store) => store.setLanguage('en')],
  ['position reset', (store) => store.restorePositions()],
]) {
  test(action + ' reports a failed write without losing a rejected draft', async () => {
    const store = freshSettings(customized);
    store.draft.outputDir = 'relative';
    const disk = { kind: 'writeSettings', path: 'settings.json', detail: 'disk full' };
    onSave = ({ settings }) => {
      throw settings.outputDir === 'relative' ? { kind: 'relativeCaptureDir' } : disk;
    };
    expect(await store.save()).toBe(false);
    expect(await run(store)).toBe(false);
    expect(store.error).toBe(errorText(disk));
    expect(store.fieldError).toBe(errorText({ kind: 'relativeCaptureDir' }));
    expect(store.invalidTab).toBe('capture');
    expect(store.saved.language).toBe('system');
    expect(store.saved.overlay).toEqual(fillOverlay(customized));
    store.revert();
    expect(store.fieldError).toBeNull();
    expect(store.error).toBe(errorText(disk));
    onSave = (args) => receipt(args, 1);
    expect(await store.restorePositions()).toBe(true);
    expect(store.error).toBeNull();
  });
}

test('a saved reset reports failed delivery alongside field validation and keeps Undo', async () => {
  const store = freshSettings(customized);
  store.draft.operatorsUrl = 'invalid';
  const delivery = { kind: 'overlayConfig', detail: 'disconnected' };
  onSave = (args) => {
    if (args.settings.operatorsUrl === 'invalid') throw { kind: 'operatorsUrl' };
    return args.undo ? receipt(args, 2, customized) : receipt(args, 1, overlayDefaults, delivery);
  };
  expect(await store.save()).toBe(false);
  const undo = await store.restoreOverlayDefaults();
  expect(store.error).toBe(errorText(delivery));
  expect(store.fieldError).toBe(errorText({ kind: 'operatorsUrl' }));
  expect(store.invalidTab).toBe('operators');
  expect(store.overlayAtDefaults).toBe(true);
  expect(store.canUndoOverlay).toBe(true);
  expect(await undo()).toBe(true);
  expect(store.saved.overlay).toEqual(fillOverlay(customized));
  expect(store.error).toBeNull();
  expect(store.fieldError).toBe(errorText({ kind: 'operatorsUrl' }));
  expect(store.draft.operatorsUrl).toBe('invalid');
  store.revert();
  expect(store.fieldError).toBeNull();
});

test('the position action resets only coordinates and docking, including after a delayed layout report', async () => {
  const store = freshSettings(customized);
  store.draft.overlay.widgets.meter.scale = 2.1;
  store.draft.overlay.widgets.curve.dock = 2;
  store.draft.outputDir = '/pending';
  let request;
  onSave = (args) => {
    request = args;
    return receipt(args, 2);
  };
  expect(await store.restorePositions()).toBe(true);
  const expected = fillOverlay(customized);
  for (const id of positionedIds) {
    expect(request.base[id]).toEqual({ scale: expected.widgets[id].scale });
    const { x, y } = overlayDefaults.widgets[id];
    Object.assign(expected.widgets[id], { x, y, dock: 0, dockY: -1 });
  }
  expect(request.settings.overlay).toEqual(expected);
  expect(request.restore).toBe('positions');
  expect(request.settings.outputDir).toBe('/captures');
  store.applyLayout({ meter: { dock: 2, scale: 3 } }, 1);
  expect(store.saved.overlay).toEqual(expected);
  expect(store.draft.overlay.widgets.curve.dock).toBe(0);
  expect(store.draft.overlay.widgets.meter.scale).toBe(2.1);
  expect(store.draft.outputDir).toBe('/pending');
  expect(store.dirty).toBe(true);
});

test('overlay defaults reset widgets, retention and rates, with undo preserving unsaved edits', async () => {
  const store = freshSettings(customized);
  store.draft.outputDir = '/pending';
  store.draft.overlay.sampleHz = 12;
  store.draft.overlay.cameraHz = 97;
  store.draft.overlay.widgets.curve.dock = 2;
  store.draft.overlay.widgets.meter.opacity = 0.2;
  const writes = [];
  onSave = (args) => {
    writes.push(args);
    return receipt(args, writes.length, args.undo ? customized : overlayDefaults);
  };
  const undo = await store.restoreOverlayDefaults();
  expect(writes[0].base).toEqual({});
  expect(writes[0].restore).toBe('overlay');
  expect(writes[0].settings.overlay).toEqual(overlayDefaults);
  expect(store.saved.overlay).toEqual(overlayDefaults);
  expect(store.overlayAtDefaults).toBe(true);
  expect(store.saved.outputDir).toBe('/captures');
  expect(store.saved.autoUpdateOperators).toBe(false);
  expect(store.draft.outputDir).toBe('/pending');
  expect(await undo()).toBe(true);
  expect(writes[1].undo).toBe(1);
  expect(store.saved.overlay).toEqual(fillOverlay(customized));
  expect(store.draft.overlay.widgets.curve.dock).toBe(2);
  expect(store.draft.overlay.widgets.meter.opacity).toBe(0.2);
  expect(store.draft.overlay.sampleHz).toBe(12);
  expect(store.draft.overlay.cameraHz).toBe(97);
  expect(store.draft.outputDir).toBe('/pending');
  expect(store.dirty).toBe(true);
  const staleUndo = await store.restoreOverlayDefaults();
  store.applyLayout({ status: { dock: 2 } }, 4);
  expect(await staleUndo()).toBe(false);
  expect(store.saved.overlay.widgets.status.dock).toBe(2);
});

for (const delayed of [false, true]) {
  test('undo preserves edits equal to defaults, delayed layout = ' + delayed, async () => {
    const store = freshSettings(customized);
    const meter = store.draft.overlay.widgets.meter;
    meter.dock = dockModes.inside;
    meter.scale = 1;
    const notify = () => store.applyLayout({ meter: { dock: 1, scale: 1.8 } }, 3);
    onSave = (args) => {
      if (!args.undo) return receipt(args, 2);
      if (!delayed) notify();
      return receipt(args, 3, customized);
    };
    const undo = await store.restoreOverlayDefaults();
    expect(await undo()).toBe(true);
    if (delayed) notify();
    expect(store.saved.overlay.widgets.meter.dock).toBe(dockModes.left);
    expect(store.draft.overlay.widgets.meter.dock).toBe(dockModes.inside);
    expect(store.draft.overlay.widgets.meter.scale).toBe(1);
    expect(store.dirty).toBe(true);
  });
}

test('a failed undo can retry the same reset until a new layout supersedes it', async () => {
  for (const drag of [false, true]) {
    const store = freshSettings(customized);
    store.draft.overlay.widgets.meter.scale = 2;
    const writes = [];
    onSave = (args) => {
      writes.push(args.undo);
      if (writes.length === 2) throw new Error('write failed');
      return receipt(args, writes.length, args.undo ? customized : overlayDefaults);
    };
    const undo = await store.restoreOverlayDefaults();
    expect(await undo()).toBe(false);
    expect(store.canUndoOverlay).toBe(true);
    expect(store.saved.overlay).toEqual(overlayDefaults);
    const retry = store.retryOverlayUndo;
    if (drag) store.applyLayout({ meter: { scale: 1.2 } }, 2);
    expect(await retry()).toBe(!drag);
    expect(store.canUndoOverlay).toBe(false);
    expect(store.retryOverlayUndo).toBeUndefined();
    expect(store.saved.overlay.widgets.meter.scale).toBe(drag ? 1.2 : 1.8);
    expect(store.draft.overlay.widgets.meter.scale).toBe(drag ? 1.2 : 2);
    expect(writes).toEqual(drag ? [undefined, 1] : [undefined, 1, 1]);
  }
});

test('returning to settings during an undo still exposes a late write failure for retry', async () => {
  const original = { ...customized, keepSeconds: 175 };
  const store = freshSettings(original);
  const pending = Promise.withResolvers();
  const requests = [];
  onSave = (args) => {
    requests.push(args.undo);
    if (requests.length === 2) return pending.promise;
    return receipt(args, requests.length, args.undo ? original : overlayDefaults);
  };
  const undo = await store.restoreOverlayDefaults();
  const write = undo();
  // Navigation drops the page-local snackbar and callback, but keeps this Pinia instance.
  const returned = useSettingsStore();
  expect(returned.saving).toBe(true);
  expect(returned.retryOverlayUndo).toBeUndefined();
  pending.reject(new Error('write failed'));
  expect(await write).toBe(false);
  expect(returned.error).toBe('write failed');
  const retry = returned.retryOverlayUndo;
  expect(typeof retry).toBe('function');
  expect(await retry()).toBe(true);
  expect(returned.error).toBeNull();
  expect(returned.saved.overlay).toEqual(fillOverlay(original));
  expect(returned.retryOverlayUndo).toBeUndefined();
  expect(await retry()).toBe(false);
  expect(requests).toEqual([undefined, 1, 1]);
});

test('a delayed failure cannot restore a retry after a drag or a committed undo', async () => {
  for (const drag of [true, false]) {
    const store = freshSettings(customized);
    onSave = (args) => {
      if (!args.undo) return receipt(args, 1);
      if (drag) {
        store.applyLayout({ meter: { scale: 1.2 } }, 2);
        throw new Error('write failed');
      }
      return receipt(args, 2, customized, { kind: 'overlayConfig', detail: 'delivery failed' });
    };
    const undo = await store.restoreOverlayDefaults();
    expect(await undo()).toBe(!drag);
    expect(store.canUndoOverlay).toBe(false);
    expect(store.retryOverlayUndo).toBeUndefined();
    expect(store.saved.overlay.widgets.meter.scale).toBe(drag ? 1.2 : 1.8);
  }
});

test('a saved reset remains visible if the running overlay cannot receive it', async () => {
  const store = freshSettings(customized);
  onSave = (args) =>
    args.undo
      ? receipt(args, 2, customized)
      : receipt(args, 1, overlayDefaults, { kind: 'overlayConfig', detail: 'delivery failed' });
  const undo = await store.restoreOverlayDefaults();
  expect(store.overlayAtDefaults).toBe(true);
  expect(store.error).toContain('delivery failed');
  expect(typeof undo).toBe('function');
  expect(await undo()).toBe(true);
  expect(store.saved.overlay).toEqual(fillOverlay(customized));
  expect(store.error).toBeNull();
});

test('a drag committed after the save wins even if delivered before the receipt', async () => {
  const store = freshSettings(customized);
  onSave = (args) => {
    store.applyLayout({ meter: { dock: 2, dockY: 0.4 } }, 3);
    return receipt(args, 2);
  };
  const undo = await store.restoreOverlayDefaults();
  expect(store.saved.overlay.widgets.meter.dock).toBe(2);
  expect(store.draft.overlay.widgets.meter.dockY).toBe(0.4);
  expect(await undo()).toBe(false);
});

for (const queued of [false, true]) {
  test('returning to default scale never revives Undo, queued = ' + queued, async () => {
    const store = freshSettings(customized);
    const scroll = () => {
      store.applyLayout({ meter: { scale: 1.1 } }, 3);
      store.applyLayout({ meter: { scale: 1 } }, 4);
    };
    let writes = 0;
    onSave = (args) => {
      writes++;
      if (queued) scroll();
      return receipt(args, 2);
    };
    const undo = await store.restoreOverlayDefaults();
    if (!queued) {
      expect(store.canUndoOverlay).toBe(true);
      scroll();
    }
    expect(store.overlayAtDefaults).toBe(true);
    expect(store.canUndoOverlay).toBe(false);
    expect(await undo()).toBe(false);
    expect(writes).toBe(1);
  });
}

test('Undo ignores pre-reset and unchanged reports but remembers out-of-order changes', async () => {
  const store = freshSettings(customized);
  let writes = 0;
  onSave = (args) => receipt(args, ++writes * 3);
  const undo = await store.restoreOverlayDefaults();
  store.applyLayout({ status: { dock: 1 } }, 2);
  store.applyLayout({ meter: { scale: 1 } }, 5);
  expect(store.canUndoOverlay).toBe(true);
  store.applyLayout({ meter: { scale: 1.1 } }, 4);
  expect(store.overlayAtDefaults).toBe(true);
  expect(store.canUndoOverlay).toBe(false);
  const next = await store.restoreOverlayDefaults();
  expect(store.canUndoOverlay).toBe(true);
  expect(await undo()).toBe(false);
  expect(await next()).toBe(true);
  expect(store.canUndoOverlay).toBe(false);
  expect(writes).toBe(3);
});

for (const queued of [false, true]) {
  test('independent layout fields survive reversed delivery, queued = ' + queued, async () => {
    const store = freshSettings();
    const notify = () => {
      store.applyLayout({ meter: { scale: 1.1 }, status: { y: 0.6 } }, 5);
      store.applyLayout({ meter: { dock: dockModes.right, dockY: 0.4, scale: 1.3 } }, 4);
      store.applyLayout({ status: { y: 0.1 }, curve: { x: 0.7 } }, 3);
      store.applyLayout({ meter: { dock: dockModes.left, x: 0.4 } }, 1);
    };
    onSave = (args) => {
      if (queued) notify();
      return receipt(args, 2);
    };
    expect(await store.save()).toBe(true);
    if (!queued) notify();
    for (const widgets of [store.saved.overlay.widgets, store.draft.overlay.widgets]) {
      expect(widgets.meter.dock).toBe(dockModes.right);
      expect(widgets.meter.dockY).toBe(0.4);
      expect(widgets.meter.scale).toBe(1.1);
      expect(widgets.meter.x).toBe(overlayDefaults.widgets.meter.x);
      expect(widgets.status.y).toBe(0.6);
      expect(widgets.curve.x).toBe(0.7);
    }
    expect(store.dirty).toBe(false);
    store.draft.overlay.widgets.meter.dockY = 0.85;
    store.applyLayout({ meter: { scale: 1.2 } }, 7);
    store.applyLayout({ meter: { dockY: 0.5 } }, 6);
    expect(store.saved.overlay.widgets.meter.dockY).toBe(0.5);
    expect(store.draft.overlay.widgets.meter.dockY).toBe(0.85);
    expect(store.dirty).toBe(true);
  });
}

test('a skipped layout notice cannot dismiss a newer save failure', () => {
  const store = freshSettings();
  store.applyLayout({ meter: { scale: 1.2 } }, 2);
  store.layoutError(new Error('failed to save 1.3'), { meter: { scale: 1.3 } }, 3);
  for (const [layout, sequence] of [
    [{ meter: { scale: 1.1 } }, 1],
    [{ meter: { scale: 1.2 } }, 2],
    [{ meter: {} }, 3],
  ]) {
    store.applyLayout(layout, sequence);
    expect(store.error).toBe('failed to save 1.3');
    expect(store.saved.overlay.widgets.meter.scale).toBe(1.2);
    expect(store.draft.overlay.widgets.meter.scale).toBe(1.2);
  }
  store.applyLayout({ meter: { scale: 1.3 } }, 4);
  expect(store.error).toBeNull();
  expect(store.saved.overlay.widgets.meter.scale).toBe(1.3);
  expect(store.dirty).toBe(false);
});

test('docking and form saves never acknowledge a failed scale change', async () => {
  const store = freshSettings();
  store.applyLayout({ meter: { scale: 1.2 } }, 1);
  const failed = { meter: { scale: 1.3 } };
  store.layoutError(new Error('scale failure'), failed, 2);
  store.applyLayout({ meter: { dock: dockModes.right, dockY: 0.4 } }, 3);
  expect(store.saved.overlay.widgets.meter.dock).toBe(dockModes.right);
  expect(store.error).toBe('scale failure');
  store.applyLayout({ status: { scale: 1.1 } }, 4);
  onSave = (args) => ({ ...receipt(args, 5), layout: {} });
  const document = globalThis.document;
  try {
    globalThis.document ??= { documentElement: {} };
    expect(await store.setLanguage('en')).toBe(true);
  } finally {
    if (!document) delete globalThis.document;
  }
  expect(store.error).toBe('scale failure');
  expect(store.saved.overlay.widgets.meter.scale).toBe(1.2);
  expect(store.draft.overlay.widgets.meter.scale).toBe(1.2);
  store.applyLayout(failed, 6);
  expect(store.error).toBeNull();
  store.layoutError(new Error('late error'), failed, 2);
  expect(store.error).toBeNull();
  expect(store.draft.overlay.widgets.meter.scale).toBe(1.3);
});

test('independent layout failures clear only after each affected field is reconciled', async () => {
  const store = freshSettings();
  store.layoutError(new Error('meter failure'), { meter: { scale: 1.3, dock: 1 } }, 2);
  store.layoutError(new Error('status failure'), { status: { x: 0.2 } }, 3);
  store.applyLayout({ meter: { dock: 1 } }, 4);
  expect(store.error).toBe('status failure');
  store.applyLayout({ status: { x: 0.2 } }, 5);
  expect(store.error).toBe('meter failure');
  store.draft.overlay.widgets.meter.scale = 1.4;
  onSave = (args) => ({ ...receipt(args, 6), layout: { meter: { scale: 1.4 } } });
  await store.save();
  expect(store.error).toBeNull();
});

test('only a later acknowledgement of the same widget field clears its warning', () => {
  const fields = positionedIds.flatMap((id) =>
    layoutKeys.map((key) => ({ [id]: { [key]: key === 'dock' ? 2 : 0.6 } })),
  );
  for (const failed of fields) {
    for (const unrelated of fields) {
      if (unrelated === failed) continue;
      for (const delayed of [false, true]) {
        const store = freshSettings();
        const fail = () => store.layoutError(new Error('save failed'), failed, 2);
        if (!delayed) fail();
        store.applyLayout(unrelated, 3);
        if (delayed) fail();
        store.applyLayout(failed, 1);
        expect(store.error).toBe('save failed');
        store.applyLayout(failed, 4);
        expect(store.error).toBeNull();
      }
    }
  }
});

test('a delayed startup receipt only retires errors from the previous overlay', () => {
  const store = freshSettings();
  const scale = { meter: { scale: 1.2 } };
  store.layoutError(new Error('previous'), scale, 2);
  store.layoutError(new Error('current'), { status: { x: 0.3 } }, 4);
  store.layoutStarted(3);
  expect(store.error).toBe('current');
  store.applyLayout({ status: { x: 0.5 } }, 5);
  store.layoutError(new Error('late'), scale, 2);
  expect(store.error).toBeNull();
});

test('a refused stale undo leaves the new drag intact when its notification arrives', async () => {
  const store = freshSettings(customized);
  onSave = (args) => receipt(args, 2);
  const undo = await store.restoreOverlayDefaults();
  onSave = (args) => {
    expect(args.undo).toBe(2);
    throw { kind: 'overlayChanged' };
  };
  expect(await undo()).toBe(false);
  expect(store.canUndoOverlay).toBe(false);
  expect(store.retryOverlayUndo).toBeUndefined();
  store.applyLayout({ meter: { dock: 2, dockY: 0.4 } }, 3);
  expect(store.saved.overlay.widgets.meter.dock).toBe(2);
  expect(store.dirty).toBe(false);
  expect(store.error).toBe(i18n.global.t('errors.overlayChanged'));
});

test('undo uses the pre-reset disk position while retaining an unrelated draft scale', async () => {
  const store = freshSettings(customized);
  store.draft.overlay.widgets.meter.scale = 1;
  onSave = (args) =>
    !args.undo
      ? receipt(args, 2)
      : receipt(args, 3, {
          widgets: { meter: { dock: 2, dockY: 0.4, scale: 1.8 } },
        });
  const undo = await store.restoreOverlayDefaults();
  expect(await undo()).toBe(true);
  expect(store.draft.overlay.widgets.meter.dock).toBe(2);
  expect(store.draft.overlay.widgets.meter.scale).toBe(1);
  expect(store.saved.overlay.widgets.meter.scale).toBe(1.8);
  expect(store.dirty).toBe(true);
});

test('a failed restore leaves the saved settings and draft unchanged', async () => {
  const store = freshSettings(customized);
  store.draft.overlay.keepSeconds = 60;
  onSave = () => Promise.reject({ kind: 'writeSettings', path: 'test', detail: 'failed' });
  expect(await store.restorePositions()).toBe(false);
  expect(await store.restoreOverlayDefaults()).toBeUndefined();
  expect(store.error).toContain('failed');
  expect(store.saved.overlay).toEqual(fillOverlay(customized));
  expect(store.draft.overlay.keepSeconds).toBe(60);
});

for (const os of ['windows', 'linux', 'macos']) {
  test(os + ' toolbar distinguishes pause, retry, and a fresh start after stop', async () => {
    platform = os;
    setActivePinia(createPinia());
    const live = useLiveStore();
    await live.load();
    const mac = os === 'macos';
    const pause = { action: 'pause', label: mac ? 'live.pause' : 'live.pauseDisplay' };
    const resume = { action: 'resume', label: mac ? 'live.resume' : 'live.resumeDisplay' };
    live.snapshot = { ...live.snapshot, phase: 'live' };
    expect(sessionAction(live, true)).toEqual(pause);
    live.snapshot = { ...live.snapshot, phase: 'paused' };
    expect(sessionAction(live, true)).toEqual(resume);
    live.snapshot = { ...live.snapshot, phase: 'error' };
    expect(sessionAction(live, true)).toEqual(mac ? resume : pause);
    expect(sessionAction(live, false)).toEqual({
      action: 'start',
      label: mac ? 'live.start' : 'live.startOverlay',
    });
  });
}

test('without live statistics the toolbar can launch but never sends pause or resume', () => {
  const unavailable = { nativeStats: false, isMacos: false, snapshot: { phase: 'stopped' } };
  expect(sessionAction(unavailable, false)).toEqual({
    action: 'start',
    label: 'live.startOverlay',
  });
  expect(sessionAction(unavailable, true)).toBeNull();
});

test('a timed setting survives both toggles across the supported range', () => {
  const config = ref();
  const keep = useRetention(config);
  for (const seconds of [1, 4, 5, 301, 600, 900, 3600]) {
    config.value = { keepSeconds: seconds };
    keep.value = true;
    expect(config.value.keepSeconds).toBe(0);
    keep.value = false;
    expect(config.value.keepSeconds).toBe(seconds);
  }
});

test('retention survives navigation but is isolated to one settings draft', () => {
  const config = ref({ keepSeconds: 900 });
  useRetention(config).value = true;
  const other = ref({ keepSeconds: 0 });
  useRetention(other).value = false;
  expect(other.value.keepSeconds).toBe(30);
  useRetention(config).value = false;
  expect(config.value.keepSeconds).toBe(900);
});

test('composition selection wins over the new tab default after the Vue update', async () => {
  const { metric, sortKey, focusDamageType } = useLiveSorting();
  for (const start of ['healing', 'all']) {
    metric.value = start;
    focusDamageType('arts');
    await nextTick();
    expect(metric.value).toBe('damage');
    expect(sortKey.value).toBe('arts');
    focusDamageType('arts');
    expect(sortKey.value).toBe('total');
  }
});

test('tab headers keep row order, translations and sort direction in sync', () => {
  const { metric, columns, sortKey, sortDesc, toggleSort } = useLiveSorting();
  const order = {
    damage: 'total share averageDps recentDps physical arts trueDamage elemental',
    healing: 'healing healingShare averageHps recentHps peakHps total',
    all: 'total share recentDps healing healingShare recentHps',
  };
  for (const [tab, keys] of Object.entries(order)) {
    metric.value = tab;
    expect(columns.value.map((column) => column.key)).toEqual(keys.split(' '));
    for (const column of columns.value) {
      for (const locale of ['zh-CN', 'en']) {
        expect(i18n.global.te(column.label, locale)).toBe(true);
        if (column.title) expect(i18n.global.te(column.title, locale)).toBe(true);
      }
      toggleSort(column.key);
      expect(sortKey.value).toBe(column.key);
      const descending = sortDesc.value;
      toggleSort(column.key);
      expect(sortDesc.value).toBe(!descending);
    }
  }
});

test('a corrected live tick replaces the same chart point and its peaks without changing history', async () => {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  const tick = (revision, gameSeconds, dps, hps, round = 1) =>
    deliver({
      ...live.snapshot,
      revision,
      phase: 'live',
      round,
      groupState: 'active',
      gameSeconds,
      recentDps: dps,
      recentHps: hps,
      rows: [{ id: 'char_test', recentDps: dps, recentHps: hps }],
    });
  tick(1, 1, 30, 5);
  tick(2, 2, 90, 10);
  tick(3, 2, 20, 15);
  expect(live.trend.map((p) => [p.seconds, p.recentDps, p.recentHps])).toEqual([
    [1, 30, 5],
    [2, 20, 15],
  ]);
  expect(live.trend[1].operators.char_test).toEqual({ dps: 20, hps: 15 });
  expect([live.peakDps, live.peakHps]).toEqual([30, 15]);
  expect(live.operatorPeaks.char_test).toEqual({ dps: 30, hps: 15 });
  tick(4, 2, 20, 15);
  tick(5, 3, 8, 2);
  tick(6, 3, 1, 1, 2);
  expect(live.history[0].trend).toHaveLength(3);
  expect(live.history[0].operatorPeaks.char_test).toEqual({ dps: 30, hps: 15 });
  expect(live.operatorPeaks.char_test).toEqual({ dps: 1, hps: 1 });
  tick(7, 4, 45, 25, 2);
  tick(8, 65, 85, 35, 2);
  tick(9, 65, 10, 2, 2);
  tick(8, 65, 85, 35, 2);
  expect(live.trend).toHaveLength(1);
  expect(live.trend[0].recentDps).toBe(10);
  expect([live.peakDps, live.peakHps]).toEqual([45, 25]);
  expect(live.operatorPeaks.char_test).toEqual({ dps: 45, hps: 25 });
});

for (const os of ['windows', 'macos']) {
  test(
    os + ' archives the corrected endpoint and clears live-only fields on a direct switch',
    async () => {
      platform = os;
      setActivePinia(createPinia());
      const live = useLiveStore();
      await live.load();
      await live.connect();
      const active = {
        ...live.snapshot,
        sessionId: 1,
        round: 1,
        phase: 'live',
        groupState: 'active',
        gameSeconds: 10,
        total: 1000,
        totalHealing: 250,
        recentDps: 100,
        recentHps: 25,
        rows: [{ id: 'char_test', recentDps: 100, recentHps: 25 }],
        board: { units: [{ key: 'char_test' }] },
      };
      deliver({ ...active, revision: 1 });
      deliver({
        ...active,
        revision: 2,
        phase: 'waitingBattle',
        gameSeconds: 12,
        groupState: 'carriedForward',
        recentDps: null,
        recentHps: null,
        board: null,
      });
      deliver({
        ...active,
        revision: 3,
        phase: 'waitingBattle',
        gameSeconds: 11,
        groupState: 'ended',
        total: 1300,
        totalHealing: 325,
        recentDps: null,
        recentHps: null,
        board: null,
      });
      expect(live.history).toHaveLength(0);
      deliver({ ...active, revision: 4, round: 2 });
      deliver({ ...active, revision: 5, round: 3 });
      expect(live.history).toHaveLength(2);
      const [unmarked, confirmed] = live.history;
      expect(confirmed.snapshot).toMatchObject({
        groupState: 'ended',
        total: 1300,
        totalHealing: 325,
      });
      expect(unmarked.snapshot).toMatchObject({
        groupState: 'lastObserved',
        total: 1000,
        board: null,
        recentDps: null,
        recentHps: null,
      });
      expect(unmarked.snapshot.rows[0]).toMatchObject({ recentDps: null, recentHps: null });
      expect([unmarked.peakDps, unmarked.peakHps]).toEqual([100, 25]);
      expect(live.snapshot.rows[0].recentDps).toBe(100);
    },
  );
}

test('a late measured settlement keeps earlier points and invalidates only the corrected tick', async () => {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  const empty = { ...live.snapshot, sessionId: 1, phase: 'waitingBattle' };
  const active = {
    ...empty,
    phase: 'live',
    groupState: 'active',
    round: 1,
    gameSeconds: 10,
    total: 1000,
    recentDps: 100,
    rows: [{ id: 'char_test', total: 1000, healing: null, recentDps: 100, recentHps: null }],
  };
  deliver({
    ...active,
    revision: 0,
    gameSeconds: 9,
    total: 900,
    recentDps: 80,
    rows: [{ id: 'char_test', total: 900, healing: null, recentDps: 80, recentHps: null }],
  });
  deliver({ ...active, revision: 1 });
  deliver({ ...empty, revision: 2 });
  expect(live.history).toHaveLength(1);
  deliver({
    ...active,
    revision: 3,
    phase: 'ended',
    groupState: 'ended',
    total: 1300,
    recentDps: null,
    rows: [{ id: 'char_test', total: 1300, healing: null, recentDps: null, recentHps: null }],
  });
  deliver({ ...active, revision: 4, round: 2 });
  expect(live.history).toHaveLength(1);
  expect(live.history[0].snapshot.total).toBe(1300);
  expect(live.history[0].snapshot.rows[0].total).toBe(1300);
  expect(live.history[0].trend.map((point) => point.recentDps)).toEqual([80]);
  expect(live.history[0].peakDps).toBe(80);
  expect(live.history[0].operatorPeaks.char_test.dps).toBe(80);
});

test('a restarted producer can reuse round 1 without inheriting the old trend or peaks', async () => {
  platform = 'macos';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  const previous = {
    ...live.snapshot,
    phase: 'live',
    sessionId: 1,
    round: 1,
    revision: 1,
    gameSeconds: 2,
    recentDps: 500,
    rows: [{ id: 'char_test', recentDps: 500, recentHps: 20 }],
  };
  deliver(previous);
  deliver({ ...previous, phase: 'starting', revision: 2, recentDps: null });
  expect(live.history).toHaveLength(0);
  deliver({
    ...previous,
    sessionId: 3,
    revision: 3,
    gameSeconds: 4,
    recentDps: 10,
    rows: [{ id: 'char_test', recentDps: 10, recentHps: null }],
  });
  expect(live.history).toHaveLength(1);
  expect(live.history[0].peakDps).toBe(500);
  expect(live.peakDps).toBe(10);
  expect(live.trend).toHaveLength(1);
  expect(live.operatorPeaks.char_test).toEqual({ dps: 10, hps: null });
});

for (const os of ['windows', 'linux', 'macos']) {
  test(
    os +
      ' subscribes on launch, only macOS starts automatically and archived groups retain provenance',
    async () => {
      platform = os;
      starts = 0;
      deliver = undefined;
      setActivePinia(createPinia());
      const live = useLiveStore();
      await live.load();
      await live.connect();
      expect(starts).toBe(os === 'macos' ? 1 : 0);
      expect(typeof deliver).toBe('function');
      const active = {
        ...live.snapshot,
        revision: 1,
        phase: 'live',
        round: 1,
        groupState: 'active',
        rows: [{ id: 'char_test', recentDps: 10, recentHps: 5 }],
      };
      deliver(active);
      deliver({ ...active, revision: 2, round: 2 });
      expect(live.history[0].snapshot.groupState).toBe('lastObserved');
      expect(live.snapshot.groupState).toBe('active');
      for (const [round, groupState] of [
        [2, 'ended'],
        [3, 'carriedForward'],
        [4, 'active'],
      ]) {
        deliver({ ...active, revision: round + 1, round, groupState });
      }
      expect(live.history.map((item) => item.snapshot.groupState)).toEqual([
        'carriedForward',
        'ended',
        'lastObserved',
      ]);
      expect(active.groupState).toBe('active');
      expect(live.snapshot.round).toBe(4);
    },
  );
}

for (const locale of ['en', 'zh-CN']) {
  test(locale + ' uses platform-specific diagnostics and localized command failures', () => {
    i18n.global.locale.value = locale;
    const exit = {
      version: '1',
      args: ['two words'],
      collector: 'collector',
      program: 'program',
      code: 1,
      message: 'example',
    };
    const mac = reportText({ ...exit, os: 'macos' });
    expect(mac).toContain('macOS');
    expect(mac).not.toMatch(/automatically on launch|启动时会自动/);
    for (const key of [
      'streamTruncated',
      'streamOversized',
      'streamInvalid',
      'streamRead',
      'appBusy',
      'appLockAccess',
    ]) {
      expect(i18n.global.te('live.diagnostics.' + key, locale)).toBe(true);
    }
    expect(mac).not.toMatch(/Windows|icacls|Proton/);
    expect(mac).toContain('two words');
    expect(reportText({ ...exit, os: 'windows' })).toContain('icacls');
    expect(reportText({ ...exit, os: 'linux' })).toContain('Proton');
    expect(errorText({ kind: 'liveStopped' })).toBe(
      locale === 'en' ? 'Live collection is stopped.' : '实时采集已停止。',
    );
    expect(i18n.global.te('live.diagnostics.lockAccess', locale)).toBe(true);
  });
}

test('a batched resume and an attribution change break curves without inventing another round', async () => {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  function tick(revision, phase, rateSegment, estimated, rate, round = 1) {
    deliver({
      ...live.snapshot,
      revision,
      phase,
      round,
      rateSegment,
      estimated,
      groupState: phase === 'live' ? 'active' : 'lastObserved',
      gameSeconds: revision,
      recentDps: rate,
      recentHps: rate,
      rows: [{ id: 'char_test', recentDps: rate, recentHps: rate }],
    });
  }
  tick(1, 'live', 1, true, 75);
  tick(2, 'spectating', 1, true, null);
  tick(3, 'live', 2, true, 21);
  expect(live.trend.map((t) => t.seconds)).toEqual([3]);
  expect(live.peakDps).toBe(75);
  tick(4, 'live', 3, false, 12);
  expect(live.trend.map((t) => t.seconds)).toEqual([4]);
  expect(live.peakDps).toBe(12);
  expect(live.peakHps).toBe(12);
  expect(live.history).toHaveLength(0);
  tick(5, 'battlePaused', 3, false, null);
  expect(live.label).not.toBe(i18n.global.t('live.displayPaused'));
  tick(6, 'uncertain', 3, false, null);
  tick(7, 'live', 4, true, 33);
  tick(8, 'live', 5, null, 15, 2);
  expect(live.history[0].snapshot.estimated).toBe(true);
  expect(live.snapshot.estimated).toBeNull();
});

test('returning to an expired spectator result does not archive the same local battle twice', async () => {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  const local = {
    ...live.snapshot,
    sessionId: 3,
    round: 7,
    estimated: true,
    rateSegment: 1,
    phase: 'live',
    rows: [{ id: 'char_test', recentDps: 100, recentHps: 25 }],
    total: 600,
    recentDps: 100,
    recentHps: 25,
    gameSeconds: 6,
  };
  deliver({ ...local, revision: 1 });
  deliver({
    ...local,
    revision: 2,
    phase: 'spectating',
    groupState: 'lastObserved',
    recentDps: null,
    recentHps: null,
  });
  deliver({
    ...local,
    revision: 3,
    phase: 'spectating',
    round: null,
    estimated: null,
    rows: [],
    total: null,
  });
  expect(live.history).toHaveLength(1);
  deliver({ ...local, revision: 4, gameSeconds: 12, rateSegment: 2, recentDps: 10, total: 700 });
  expect(live.history).toHaveLength(0);
  expect(live.peakDps).toBe(100);
  expect(live.trend).toHaveLength(1);
  deliver({ ...local, revision: 5, round: 8 });
  expect(live.history).toHaveLength(1);
  expect(live.history[0].snapshot.total).toBe(700);
});

test('a short display pause breaks the plotted line without dropping the local round or peaks', async () => {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  function tick(revision, phase, seconds, rate) {
    deliver({
      ...live.snapshot,
      revision,
      phase,
      round: 5,
      groupState: 'active',
      rateSegment: 1,
      gameSeconds: seconds,
      recentDps: rate,
      recentHps: rate,
      rows: [{ id: 'char_test', recentDps: rate, recentHps: rate }],
    });
  }
  tick(1, 'live', 1, 100);
  tick(2, 'live', 2, 120);
  tick(3, 'paused', 2, null);
  tick(4, 'live', 3, 40);
  tick(5, 'live', 4, 60);
  expect(live.trend.map((point) => point.seconds)).toEqual([3, 4]);
  expect([live.peakDps, live.peakHps]).toEqual([120, 120]);
  expect(live.history).toHaveLength(0);
});

test('archive corrections do not reopen a cleared widget or replace the next battle', async () => {
  for (const nextRound of [null, 2]) {
    for (const total of [600, 601]) {
      platform = 'windows';
      setActivePinia(createPinia());
      const live = useLiveStore();
      await live.load();
      await live.connect();
      const empty = { ...live.snapshot, sessionId: 42, phase: 'waitingBattle' };
      const end = {
        ...empty,
        round: 1,
        groupState: 'ended',
        gameSeconds: 2,
        estimated: false,
        total: 600,
        totalHealing: 150,
        rows: [{ id: 'a', total: 600, healing: 150 }],
      };
      deliver({ ...end, revision: 1 });
      const active = nextRound
        ? { ...end, round: 2, groupState: 'active', total: 9, phase: 'live' }
        : empty;
      deliver({ ...active, revision: 2 });
      const id = live.history[0].id;
      deliver({
        ...end,
        revision: 3,
        archiveOnly: true,
        total,
        totalHealing: total / 4,
        estimated: true,
        rows: [{ id: 'a', total, healing: total / 4 }],
      });
      deliver({ ...end, revision: 2, archiveOnly: true });
      expect(live.snapshot.round).toBe(nextRound);
      expect(live.snapshot.total).toBe(active.total);
      expect(live.history).toHaveLength(1);
      expect(live.history[0].id).toBe(id);
      expect(live.history[0].snapshot).toMatchObject({
        total,
        totalHealing: total / 4,
        estimated: true,
      });
    }
  }
});

test('carried settlement retains real points, measured replacement rolls back all same-tick peaks', async () => {
  for (const expired of [true, false]) {
    setActivePinia(createPinia());
    const live = useLiveStore();
    await live.load();
    await live.connect();
    const empty = { ...live.snapshot, sessionId: 3, phase: 'waitingBattle' };
    const tick = (revision, gameSeconds, dps, groupState, archiveOnly = false) => {
      const total = groupState === 'ended' ? 150 : gameSeconds === 2 ? 600 : 100;
      deliver({
        ...empty,
        revision,
        gameSeconds,
        round: 1,
        groupState,
        archiveOnly,
        phase: groupState === 'active' ? 'live' : 'waitingBattle',
        recentDps: dps,
        recentHps: dps === null ? null : dps / 4,
        total,
        totalHealing: total / 4,
        rows: [
          {
            id: 'a',
            total,
            healing: total / 4,
            recentDps: dps,
            recentHps: dps === null ? null : dps / 4,
          },
        ],
      });
    };
    tick(1, 1, 10, 'active');
    tick(2, 2, 500, 'active');
    tick(3, 2, null, 'carriedForward');
    expect(live.peakDps).toBe(500);
    expect(live.trend).toHaveLength(2);
    if (expired) deliver({ ...empty, revision: 4 });
    tick(5, 2, null, 'ended', expired);
    if (!expired) deliver({ ...empty, revision: 6 });
    const record = live.history[0];
    expect(record.trend.map((p) => p.seconds)).toEqual([1]);
    expect([record.peakDps, record.peakHps]).toEqual([10, 2.5]);
    expect(record.operatorPeaks.a).toEqual({ dps: 10, hps: 2.5 });
  }
});

test('silent macOS startup failures use the copied exit and the selected language', () => {
  for (const locale of ['zh-CN', 'en']) {
    i18n.global.locale.value = locale;
    for (const [code, key] of [
      [74, 'appLockAccess'],
      [75, 'appBusy'],
      [78, 'invalidDefaults'],
    ]) {
      const exit = {
        code,
        os: 'macos',
        message: null,
        args: [],
        collector: 'c',
        program: 'p',
        version: '1',
      };
      const diagnosis = i18n.global.t('live.diagnostics.' + key);
      expect(i18n.global.te('live.diagnostics.' + key, locale)).toBe(true);
      expect(reportText(exit)).toContain(diagnosis);
      expect(reportText(exit)).not.toContain(i18n.global.t('report.noMessage'));
      expect(reportText({ ...exit, os: 'windows' })).not.toContain(diagnosis);
    }
  }
});

async function liveReplay() {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  const base = {
    ...live.snapshot,
    sessionId: 8,
    groupState: 'active',
    phase: 'live',
    estimated: true,
  };
  let revision = 0;
  const tick = (round, gameSeconds, total, dps, changes = {}) => {
    const rates = { recentDps: dps, recentHps: dps === null ? null : dps / 4 };
    deliver({
      ...base,
      revision: ++revision,
      round,
      gameSeconds,
      total,
      totalHealing: total / 4,
      rows: round === null ? [] : [{ id: 'a', total, healing: total / 4, ...rates }],
      ...rates,
      ...changes,
    });
  };
  return { live, tick };
}

test('legacy line settings carry over without linking the two palettes', () => {
  const legacy = { metric: 'hps', lineWidth: 4, smooth: false, palette: ['#010203'] };
  const { curve } = fillOverlay({ widgets: { curve: legacy } }).widgets;
  expect(curve.hps).toMatchObject({ lineWidth: 4, smooth: false, dashed: true });
  expect(curve.hps.palette[0]).toBe('#010203');
  curve.hps.palette[0] = '#FF0000';
  expect(curve.palette[0]).toBe('#010203');
  const dual = fillOverlay({ widgets: { curve: { ...legacy, dualAxis: true } } }).widgets.curve;
  expect(dual.hps.palette).toEqual(overlayDefaults.widgets.curve.hps.palette);
  expect(dual.hps.lineWidth).toBe(4);
});

test('saved styles keep independent stroke settings and palettes across an axis swap', async () => {
  const { live, tick } = await liveReplay();
  tick(1, 1, 20, 20);
  const { curve } = fillOverlay({
    widgets: {
      curve: {
        swapAxes: true,
        lineWidth: 0,
        dashed: true,
        palette: ['#102030'],
        hps: { lineWidth: 9, smooth: false, dashed: false, palette: ['#AABBCC'] },
      },
    },
  }).widgets;
  expect(curve).toMatchObject({ swapAxes: true, lineWidth: 1, dashed: true, smooth: true });
  expect(curve.hps).toMatchObject({ lineWidth: 6, dashed: false, smooth: false });
  const colors = () =>
    operatorLines(live.trendColors, live.snapshot.rows, 'all', curve).map(({ rate, color }) => [
      rate,
      color,
    ]);
  expect(colors()).toEqual([
    ['dps', '#102030'],
    ['hps', '#AABBCC'],
  ]);
  curve.swapAxes = false;
  expect(colors()).toEqual([
    ['dps', '#102030'],
    ['hps', '#AABBCC'],
  ]);
});

test('all operator lines keep their colors and order across rank changes, gaps and history', async () => {
  const { live, tick } = await liveReplay();
  const rows = Array.from({ length: 10 }, (_, i) => ({
    id: `char_${i}`,
    name: `Unit ${i}`,
    total: 20 - i,
    healing: i < 4 ? 12 - i : 0,
    recentDps: 2,
    recentHps: i < 4 ? 1 : 0,
  }));
  tick(1, 1, 155, 20, { rows });
  const lines = (metric = 'all', source = live) =>
    operatorLines(source.trendColors, source.snapshot.rows, metric, overlayDefaults.widgets.curve);
  const initial = lines();
  expect(initial.map((line) => line.id)).toEqual(
    rows.flatMap((row) => (row.healing ? [row.id, row.id] : [row.id])),
  );
  expect(new Set(initial.map((line) => line.color)).size).toBe(14);
  expect(lines('damage')).toEqual(initial.filter((line) => line.rate === 'dps'));
  expect(lines('healing')).toEqual(initial.filter((line) => line.rate === 'hps'));
  const reversed = rows.toReversed().map((row, i) => ({
    ...row,
    total: 50 - i,
    healing: row.healing ? 30 - i : 0,
  }));
  tick(1, 2, 455, 300, { rows: reversed });
  expect(lines()).toEqual(initial);
  tick(1, 304, 460, 5, {
    rows: [{ ...rows[0], id: 'char_new', total: 5, healing: 0 }, ...reversed],
  });
  expect(lines().slice(0, -1)).toEqual(initial);
  expect(lines().at(-1).id).toBe('char_new');
  const final = lines();
  tick(2, 1, 50, 1, { rows: [reversed[0]] });
  expect(lines().map((line) => line.id)).toEqual(['char_9']);
  expect(lines()[0].color).toBe(initial.at(-1).color);
  expect(lines('all', live.history[0])).toEqual(final);

  const newcomer = { ...rows[0], id: 'char_00', healing: 0 };
  tick(3, 1, 39, 2, { rows: [rows[1], newcomer] });
  expect(lines().map((line) => line.id)).toEqual(['char_00', 'char_1', 'char_1']);
  expect(lines().slice(1)).toEqual(initial.slice(2, 4));
  expect(final.map((line) => line.color)).not.toContain(lines()[0].color);
  tick(1, 1, 20, 1, { sessionId: 9, rows: [newcomer] });
  expect(lines()[0].color).toBe(initial[0].color);
  expect(
    lines(
      'all',
      live.history.find((item) => item.round === 3),
    ).slice(1),
  ).toEqual(initial.slice(2, 4));
});

test('an archived first wave shares its colors with the first displayed wave', async () => {
  const { live, tick } = await liveReplay();
  const row = (id) => ({ id, name: id, total: 10, healing: 0, recentDps: 1, recentHps: 0 });
  tick(1, 10, 20, null, {
    archiveOnly: true,
    groupState: 'ended',
    phase: 'ended',
    rows: [row('C'), row('B')],
  });
  tick(2, 1, 20, 2, { rows: [row('C'), row('A')] });
  const lines = (record) =>
    operatorLines(
      record.trendColors,
      record.snapshot.rows,
      'damage',
      overlayDefaults.widgets.curve,
    );
  const [b, c] = lines(live.history[0]);
  const [a, current] = lines(live);
  expect([a.id, b.id, c.id, current.id]).toEqual(['A', 'B', 'C', 'C']);
  expect(current.color).toBe(c.color);
  expect(new Set([a.color, b.color, c.color]).size).toBe(3);
});

test('a queued spike updates history without reviving rates after an interruption', async () => {
  for (const phase of [
    null,
    'waitingBattle',
    'uncertain',
    'spectating',
    'battlePaused',
    'syncing',
  ]) {
    const { live, tick } = await liveReplay();
    tick(1, 0, 0, null);
    tick(1, 1, 100, 100);
    if (phase) {
      tick(1, 1.02, 1020, null, { phase, groupState: 'lastObserved' });
      tick(1, 1.02, 1020, 1000, { archiveOnly: true });
      expect(live.snapshot).toMatchObject({
        phase,
        board: null,
        recentDps: null,
        recentHps: null,
      });
      expect(live.snapshot.rows[0]).toMatchObject({ recentDps: null, recentHps: null });
      expect(live.history).toHaveLength(0);
    } else {
      tick(1, 1.02, 1020, 1000);
    }
    const settled = { phase: 'waitingBattle', groupState: 'ended' };
    tick(1, 1.04, 1020, null, settled);
    tick(1, 1.06, 1050, null, settled);
    tick(2, 0, 0, null);
    const [record] = live.history;
    expect(record.snapshot).toMatchObject({ total: 1050, totalHealing: 262.5, board: null });
    expect([record.peakDps, record.peakHps]).toEqual([1000, 250]);
    expect(record.operatorPeaks.a).toEqual({ dps: 1000, hps: 250 });
    expect(record.trend.map((point) => point.seconds)).toEqual([0, 1, 1.02]);
  }
});

test('a queued spike stays with its original round across resume, empty starts and stderr EOF', async () => {
  for (const path of ['resume', 'emptyStart', 'eof']) {
    const { live, tick } = await liveReplay();
    tick(1, 0, 0, null);
    tick(1, 1, 100, 100);
    const phase = path === 'eof' ? 'waitingBattle' : 'waitingDamage';
    tick(1, 1.02, 1020, null, { phase, groupState: 'lastObserved' });
    tick(1, 1.02, 1020, 1000, { archiveOnly: true });
    expect(live.snapshot).toMatchObject({ phase, board: null, recentDps: null, recentHps: null });
    if (path === 'resume') {
      tick(1, 1.04, 1030, null, { rateSegment: 2 });
      expect(live.trend.map((point) => point.seconds)).toEqual([1.04]);
      tick(1, 1.06, 1050, null, { phase: 'ended', groupState: 'ended' });
    } else {
      tick(null, null, null, null, { phase, groupState: null });
      if (path === 'eof')
        tick(1, 1.06, 1050, null, { archiveOnly: true, phase, groupState: 'ended' });
    }
    tick(2, 0, 7, null);
    expect(live.history).toHaveLength(1);
    const [record] = live.history;
    expect(record.snapshot.total).toBe(path === 'emptyStart' ? 1020 : 1050);
    expect([record.peakDps, record.peakHps]).toEqual([1000, 250]);
    expect(record.operatorPeaks.a).toEqual({ dps: 1000, hps: 250 });
    expect([live.peakDps, live.peakHps]).toEqual([null, null]);
  }
});

test('50 Hz trends cover ordinary and extended boss waves before rolling at five minutes', async () => {
  const { live, tick } = await liveReplay();
  for (const [round, duration] of [
    [1, 90],
    [2, 225],
    [3, 301],
  ]) {
    for (let i = 0; i <= duration * 50; i++) {
      tick(round, i / 50, i * 2, i === 1 ? 900 : 100);
    }
    const start = Math.max(0, duration - 300);
    const expected = Array.from({ length: (duration - start) * 2 + 1 }, (_, i) => start + i / 2);
    expect(live.trend.map((p) => p.seconds)).toEqual(expected);
    expect(live.trend.at(-1).operators.a).toEqual({ dps: 100, hps: 25 });
    expect([live.peakDps, live.peakHps]).toEqual([900, 225]);
    tick(round + 1, 0, 0, null);
    expect(live.history[0].trend.map((p) => p.seconds)).toEqual(expected);
    expect(live.history[0].operatorPeaks.a).toEqual({ dps: 900, hps: 225 });
  }
});

test('a measured end only supersedes changed counters, including after visible expiry', async () => {
  for (const mode of ['direct', 'expired', 'reactivated']) {
    for (const archiveOnly of [true, false]) {
      for (const total of [600, 150]) {
        const { live, tick } = await liveReplay();
        tick(1, 1, 100, 20);
        tick(1, 2, 600, 500);
        if (mode !== 'direct') {
          tick(1, 2, 600, null, { phase: 'spectating', groupState: 'lastObserved' });
          tick(null, null, 0, null, { phase: 'spectating', groupState: null });
          if (mode === 'reactivated') {
            tick(1, 2, 600, null, { rateSegment: 2 });
            expect(live.peakDps).toBe(500);
          }
        }
        tick(1, 2, total, null, { groupState: 'ended', phase: 'ended', archiveOnly });
        tick(2, 1, 9, null);
        const dps = total === 600 ? 500 : 20;
        expect(live.history).toHaveLength(1);
        expect(live.history[0]).toMatchObject({
          peakDps: dps,
          peakHps: dps / 4,
          operatorPeaks: { a: { dps, hps: dps / 4 } },
          snapshot: { total, groupState: 'ended' },
        });
        if (total === 150) expect(live.history[0].trend.some((p) => p.seconds === 2)).toBe(false);
      }
    }
  }
});

test('frozen snapshots and status transitions cannot overwrite a settled archive on Stop', async () => {
  for (const phase of ['stopped', 'error']) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 100, null);
    tick(1, 1, 100, null, { phase: 'paused' });
    tick(1, 2, 120, null, { archiveOnly: true, phase: 'waitingBattle', groupState: 'ended' });
    for (const state of ['paused', phase, 'starting']) {
      tick(1, 1, 100, null, {
        phase: state,
        launcherTransition: state !== 'paused',
        groupState: 'lastObserved',
      });
      expect(live.snapshot.total).toBe(100);
      expect(live.history[0].snapshot).toMatchObject({ total: 120, groupState: 'ended' });
    }
    tick(2, 1, 10, null, { sessionId: 9 });
    expect(live.history).toHaveLength(1);
    expect(live.history[0].snapshot).toMatchObject({ total: 120, groupState: 'ended' });
  }
});

test('a paused settlement does not evict the oldest of 19 previous rounds on resume', async () => {
  for (const resume of [true, false]) {
    const { live, tick } = await liveReplay();
    for (let round = 1; round <= 20; round++) tick(round, 1, round, null);
    const previous = live.history.map((r) => r.id);
    expect(previous).toHaveLength(19);
    tick(20, 1, 20, null, { phase: 'paused' });
    for (const total of [110, 120]) {
      tick(20, 2, total, null, { archiveOnly: true, phase: 'waitingBattle', groupState: 'ended' });
      tick(20, 1, 20, null, { phase: 'paused' });
      expect(live.history.map((r) => r.id)).toEqual(previous);
    }
    if (resume) {
      tick(20, 2, 120, null, { phase: 'ended', groupState: 'ended' });
      expect(live.history.map((r) => r.id)).toEqual(previous);
      expect(live.history.at(-1).snapshot.total).toBe(1);
    } else {
      tick(20, 1, 20, null, {
        phase: 'stopped',
        launcherTransition: true,
        groupState: 'lastObserved',
      });
      expect(live.history).toHaveLength(19);
      expect(live.history[0].snapshot.total).toBe(120);
    }
    tick(21, 1, 21, null);
    expect(live.history.map((r) => r.round)).toEqual(Array.from({ length: 19 }, (_, i) => 20 - i));
    expect(live.history[0].snapshot).toMatchObject({ total: 120, groupState: 'ended' });
  }
});

test('producer diagnostics may carry the final measured row after an archive correction', async () => {
  for (const phase of ['error', 'starting']) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 100, null);
    tick(1, 2, 150, null, { archiveOnly: true, phase: 'waitingBattle', groupState: 'ended' });
    tick(1, 3, 160, null, { phase, groupState: 'ended' });
    expect(live.history).toHaveLength(0);
    expect(live.snapshot.total).toBe(160);
    tick(2, 1, 9, null);
    expect(live.history[0].snapshot).toMatchObject({
      total: 160,
      totalHealing: 40,
      gameSeconds: 3,
      groupState: 'ended',
    });
  }
});

test('intermediate settlement amendments preserve the same peak rollback as separate delivery', async () => {
  for (const first of [true, false])
    for (const second of [true, false]) {
      const { live, tick } = await liveReplay();
      tick(1, 1, 100, null);
      tick(1, 2, 600, 500);
      tick(1, 2, 150, null, { phase: 'ended', groupState: 'ended', archiveOnly: first });
      tick(1, 3, 160, null, { phase: 'ended', groupState: 'ended', archiveOnly: second });
      tick(2, 1, 9, null);
      expect(live.history[0]).toMatchObject({
        peakDps: null,
        peakHps: null,
        operatorPeaks: {},
        snapshot: { total: 160, groupState: 'ended' },
      });
      expect(live.history[0].trend.map((p) => p.seconds)).toEqual([1]);
    }
});

test('settlement trims old chart points on the display and in archive-only updates', async () => {
  for (const archiveOnly of [true, false])
    for (const endpoint of [302, 310]) {
      const { live, tick } = await liveReplay();
      tick(1, 1, 100, null);
      tick(1, 2, 600, 500);
      tick(1, 3, 650, 50);
      tick(1, 3, 650, null, { phase: 'spectating', groupState: 'lastObserved' });
      tick(1, endpoint, 700, null, {
        phase: 'ended',
        groupState: 'ended',
        rateSegment: 3,
        archiveOnly,
      });
      const expected = endpoint === 302 ? [2, 3] : [];
      if (!archiveOnly) expect(live.trend.map((p) => p.seconds)).toEqual(expected);
      tick(2, 1, 9, null);
      expect(live.history[0].trend.map((p) => p.seconds)).toEqual(expected);
      expect(live.history[0].peakDps).toBe(500);
    }
});

test('a roster amendment before settlement drops only the invalid team peaks', async () => {
  for (const archiveOnly of [true, false]) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 100, null);
    tick(1, 2, 600, 500);
    const row = (id, total, healing) => ({ id, total, healing, recentDps: null, recentHps: null });
    tick(1, 2, 620, null, {
      archiveOnly: true,
      phase: 'waitingBattle',
      groupState: 'lastObserved',
      rows: [row('a', 600, 150), row('b', 20, 5)],
    });
    tick(1, 3, 680, null, {
      archiveOnly,
      phase: 'waitingBattle',
      groupState: 'ended',
      totalHealing: 155,
      rows: [row('a', 650, 150), row('b', 30, 5)],
    });
    tick(2, 1, 10, null);
    expect(live.history).toHaveLength(1);
    expect(live.history[0]).toMatchObject({
      peakDps: null,
      peakHps: null,
      operatorPeaks: { a: { dps: 500, hps: 125 } },
      snapshot: { total: 680, totalHealing: 155, groupState: 'ended' },
    });
  }
});

test('a batched roster amendment survives a live update before settlement', async () => {
  const { live, tick } = await liveReplay();
  const rows = (a, b) => [
    { id: 'a', total: a, healing: 150, recentDps: null, recentHps: null },
    { id: 'b', total: b, healing: 5, recentDps: null, recentHps: null },
  ];
  tick(1, 1, 100, null);
  tick(1, 2, 600, 500);
  tick(1, 2, 620, null, {
    phase: 'waitingBattle',
    groupState: 'lastObserved',
    archiveOnly: true,
    rows: rows(600, 20),
  });
  expect(live.snapshot.total).toBe(600);
  tick(1, 2.5, 645, null, { rows: rows(620, 25), totalHealing: 155 });
  expect(live.history).toHaveLength(0);
  expect([live.peakDps, live.peakHps]).toEqual([null, null]);
  expect(live.trend.find((point) => point.seconds === 2)).toMatchObject({
    recentDps: null,
    recentHps: null,
    operators: { a: { dps: 500, hps: 125 } },
  });
  tick(1, 3, 680, null, {
    phase: 'ended',
    groupState: 'ended',
    rows: rows(650, 30),
    totalHealing: 155,
  });
  tick(2, 1, 10, null);
  expect(live.history).toHaveLength(1);
  expect(live.history[0]).toMatchObject({
    peakDps: null,
    peakHps: null,
    operatorPeaks: { a: { dps: 500, hps: 125 } },
    snapshot: { total: 680, totalHealing: 155 },
  });
});

test('offsetting corrections change operator peaks independently of team peaks', async () => {
  for (const archiveOnly of [true, false])
    for (const change of ['damage', 'healing', 'roster']) {
      const { live, tick } = await liveReplay();
      const row = (id, total, healing, recentDps = null, recentHps = null) => ({
        id,
        total,
        healing,
        recentDps,
        recentHps,
      });
      tick(1, 1, 120, null, { rows: [row('a', 100, 25), row('b', 20, 5)] });
      tick(1, 2, 720, 600, {
        rows: [row('a', 600, 150, 500, 125), row('b', 120, 30, 100, 25)],
      });
      const d = change === 'damage' ? 5 : 0;
      const h = change === 'healing' ? 5 : 0;
      tick(1, 2, 720, null, {
        archiveOnly,
        phase: 'waitingBattle',
        groupState: 'ended',
        rows: [row('a', 600 + d, 150 + h), row(change === 'roster' ? 'c' : 'b', 120 - d, 30 - h)],
      });
      tick(2, 1, 10, null);
      const record = live.history[0];
      const team = change === 'roster' ? [null, null] : [600, 150];
      expect([record.peakDps, record.peakHps]).toEqual(team);
      const point = record.trend.at(-1);
      expect([point.recentDps, point.recentHps]).toEqual(team);
      expect(record.operatorPeaks.a).toEqual({ dps: d ? null : 500, hps: h ? null : 125 });
      if (change === 'roster') expect(record.operatorPeaks.b).toBeUndefined();
      else expect(record.operatorPeaks.b).toEqual({ dps: d ? null : 100, hps: h ? null : 25 });
    }
});

test('last observations apply roster replacements without erasing unchanged operator rates', async () => {
  for (const archiveOnly of [true, false])
    for (const add of [true, false]) {
      const { live, tick } = await liveReplay();
      tick(1, 1, 100, null);
      tick(1, 2, 600, 500);
      const rows = [{ id: 'a', total: 600, healing: 150, recentDps: null, recentHps: null }];
      if (add) rows.push({ id: 'b', total: 0, healing: 0, recentDps: null, recentHps: null });
      tick(1, 2, 600, null, {
        rows,
        phase: 'waitingBattle',
        groupState: 'lastObserved',
        archiveOnly,
      });
      tick(2, 1, 1, null);
      const record = live.history[0];
      expect(record).toMatchObject({
        peakDps: add ? null : 500,
        peakHps: add ? null : 125,
        operatorPeaks: { a: { dps: 500, hps: 125 } },
      });
      expect(record.trend.at(-1)).toMatchObject({
        recentDps: add ? null : 500,
        recentHps: add ? null : 125,
        operators: { a: { dps: 500, hps: 125 } },
      });
    }
});

test('a correction rolls back only affected peaks and chart series, including repeated corrections', async () => {
  for (const archiveOnly of [true, false])
    for (const mode of ['damage', 'healing', 'types', 'both']) {
      const { live, tick } = await liveReplay();
      tick(1, 1, 100, null);
      tick(1, 2, 600, 500, {
        rows: [
          {
            ...live.snapshot.rows[0],
            total: 600,
            healing: 150,
            physical: 600,
            arts: 0,
            recentDps: 500,
            recentHps: 125,
          },
        ],
      });
      const end = (total, healing) =>
        tick(1, 2, total, null, {
          phase: 'ended',
          groupState: 'ended',
          archiveOnly,
          totalHealing: healing,
          rows: [
            { id: 'a', total, healing, physical: 0, arts: total, recentDps: null, recentHps: null },
          ],
        });
      const dps = ['damage', 'both'].includes(mode) ? null : 500;
      const hps = ['healing', 'both'].includes(mode) ? null : 125;
      if (mode === 'both') end(600, 155);
      end(dps === null ? 650 : 600, hps === null ? 155 : 150);
      tick(2, 1, 1, null);
      const record = live.history[0];
      expect([record.peakDps, record.peakHps]).toEqual([dps, hps]);
      if (mode === 'both') {
        expect(record.operatorPeaks).toEqual({});
        expect(record.trend.map((p) => p.seconds)).toEqual([1]);
      } else {
        expect(record.operatorPeaks.a).toEqual({ dps, hps });
        expect(record.trend.at(-1)).toMatchObject({
          seconds: 2,
          recentDps: dps,
          recentHps: hps,
          operators: { a: { dps, hps } },
        });
      }
    }
});

test('correcting one operator preserves the second operator and the other team metric', async () => {
  const { live, tick } = await liveReplay();
  const b = { id: 'b', total: 200, healing: 50, recentDps: 150, recentHps: 40 };
  tick(1, 1, 100, null, {
    rows: [
      { id: 'a', total: 50, healing: 15 },
      { ...b, total: 50, healing: 10, recentDps: null, recentHps: null },
    ],
  });
  tick(1, 2, 600, 500, {
    rows: [{ id: 'a', total: 400, healing: 100, recentDps: 350, recentHps: 85 }, b],
  });
  tick(1, 2, 600, null, {
    phase: 'ended',
    groupState: 'ended',
    totalHealing: 155,
    rows: [
      { id: 'a', total: 400, healing: 105, recentDps: null, recentHps: null },
      { ...b, recentDps: null, recentHps: null },
    ],
  });
  expect(live.operatorPeaks).toEqual({ a: { dps: 350, hps: null }, b: { dps: 150, hps: 40 } });
  expect(live.trend.at(-1).operators).toEqual(live.operatorPeaks);
  expect([live.peakDps, live.peakHps]).toEqual([500, null]);
});

test('a roster change at a paused tick rolls back the team peak independently of the chart', async () => {
  for (const paused of [false, true]) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 100, null);
    tick(1, 2, 600, 500);
    const a = live.snapshot.rows[0];
    if (paused) tick(1, 2, 600, null, { phase: 'paused' });
    tick(1, 2, 600, null, {
      rows: [a, { id: 'b', total: 0, healing: 0, recentDps: null, recentHps: null }],
    });
    tick(2, 1, 10, null);
    expect(live.history[0]).toMatchObject({
      peakDps: null,
      peakHps: null,
      operatorPeaks: { a: { dps: 500, hps: 125 } },
    });
  }
});

test('a rejected start reports its cause while stopped and clears on retry', async () => {
  setActivePinia(createPinia());
  const overlay = useOverlayStore();
  const live = useLiveStore();
  platform = 'linux';
  await live.load();
  try {
    startFailure = { kind: 'gameNotRunning' };
    await live.start();
    await overlay.refresh();
    expect(overlay.running).toBe(false);
    expect(overlay.reportableExit).toBeNull();
    expect(overlay.error).toBe(errorText(startFailure));
    expect(sessionAction(live, overlay.running)?.action).toBe('start');
    startFailure = undefined;
    readStatus = () => ({ state: 'running', editing: false });
    await live.start();
    expect(overlay.error).toBeNull();
    expect(overlay.running).toBe(true);
  } finally {
    startFailure = undefined;
    readStatus = undefined;
  }
});

test('a normal exit and a retry awaiting status have no reportable failure', async () => {
  setActivePinia(createPinia());
  const overlay = useOverlayStore();
  const first = { state: 'exited', id: 1, os: 'macos', code: 75, message: null };
  const second = { ...first, id: 2, code: 78 };
  try {
    readStatus = () => ({
      ...first,
      os: 'windows',
      code: 0,
      message: 'Closed from the tray menu.',
    });
    await overlay.refresh();
    expect(overlay.reportableExit).toBeNull();
    readStatus = () => first;
    await overlay.refresh();
    expect(overlay.reportableExit?.code).toBe(75);
    const old = Promise.withResolvers();
    const replacement = Promise.withResolvers();
    readStatus = () => old.promise;
    const poll = overlay.refresh();
    readStatus = () => replacement.promise;
    const pending = overlay.start();
    old.resolve(first);
    await poll;
    expect(overlay.busy).toBe(true);
    expect(overlay.reportableExit).toBeNull();
    replacement.resolve(second);
    await pending;
    expect(overlay.reportableExit?.code).toBe(78);
    readStatus = () => Promise.reject(new Error('status failed'));
    await overlay.start();
    expect(overlay.reportableExit).toBeNull();
  } finally {
    readStatus = undefined;
  }
});

test('a hidden expiry and same-round return leave no duplicate and archive the latest peaks', async () => {
  for (const oldEndpoint of [true, false]) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 300, 100);
    tick(1, 1, 300, null, { phase: 'paused' });
    if (oldEndpoint) tick(1, 2, 400, null, { archiveOnly: true, groupState: 'lastObserved' });
    tick(1, 3, 500, null, { rateSegment: 2 });
    expect(live.history).toHaveLength(0);
    tick(1, 4, 800, 300, { rateSegment: 2 });
    tick(1, 5, 1100, 300, { rateSegment: 2 });
    tick(1, 6.5, 1200, null, { archiveOnly: true, groupState: 'ended' });
    tick(null, null, 0, null, { phase: 'waitingBattle' });
    expect(live.history).toHaveLength(1);
    expect(live.history[0]).toMatchObject({
      peakDps: 300,
      peakHps: 75,
      operatorPeaks: { a: { dps: 300, hps: 75 } },
      snapshot: { total: 1200, totalHealing: 300, groupState: 'ended' },
    });
  }
});

test('intermediate archives precede a displayed round even without its final amendment', async () => {
  for (const pause of [true, false]) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 100, 10);
    if (pause) tick(1, 1, 100, null, { phase: 'paused' });
    tick(2, 1, 20, null, { archiveOnly: true, groupState: 'ended' });
    tick(3, 1, 30, null);
    expect(live.history.map((item) => item.round)).toEqual([2, 1]);
    for (let round = 4; round < 20; round++) tick(round, 1, round, null, { archiveOnly: true });
    for (const round of [20, 21, 22]) tick(round, 1, round, null);
    expect(live.history.map((item) => item.round)).toEqual(
      Array.from({ length: 19 }, (_, i) => 21 - i),
    );
  }
});

test('same-clock resume breaks the chart but keeps the peak checkpoint for measured corrections', async () => {
  for (const archiveOnly of [true, false]) {
    const { live, tick } = await liveReplay();
    tick(1, 1, 100, 20);
    tick(1, 2, 600, 500);
    tick(1, 2, 600, null, { phase: 'paused' });
    tick(1, 2, 600, 500);
    expect(live.trend.map((point) => point.seconds)).toEqual([2]);
    expect(live.peakDps).toBe(500);
    tick(1, 2, 150, null, { groupState: 'ended', phase: 'waitingBattle', archiveOnly });
    tick(2, 1, 9, null);
    expect(live.history[0]).toMatchObject({
      peakDps: 20,
      peakHps: 5,
      operatorPeaks: { a: { dps: 20, hps: 5 } },
      snapshot: { total: 150 },
    });
    expect(live.history[0].trend).toHaveLength(0);
  }
});

test('batched endpoints are archived in order without flashing on the live board', async () => {
  platform = 'windows';
  setActivePinia(createPinia());
  const live = useLiveStore();
  await live.load();
  await live.connect();
  const row = {
    ...live.snapshot,
    sessionId: 2,
    phase: 'live',
    round: 1,
    groupState: 'active',
    total: 100,
    rows: [{ id: 'a', total: 100 }],
  };
  deliver({ ...row, revision: 1 });
  for (const round of [1, 2]) {
    deliver({
      ...row,
      archiveOnly: true,
      revision: round + 1,
      phase: 'waitingBattle',
      round,
      groupState: 'ended',
      total: 120 * round,
    });
    expect(live.snapshot.total).toBe(100);
  }
  deliver({ ...row, round: 3, revision: 4, total: 9 });
  expect(live.history.map((r) => [r.round, r.snapshot.total])).toEqual([
    [2, 240],
    [1, 120],
  ]);
  expect(live.snapshot.total).toBe(9);
});

test('smooth lines pass through every sample without overshooting a jump', () => {
  const numbers = (d) => d.match(/-?\d+(\.\d+)?/g).map(Number);
  expect(
    linePath([
      { seconds: 0, x: 0, y: 10 },
      { seconds: 1, x: 10, y: 20 },
    ]),
  ).toBe('M0 10 L10 20');
  // A rate that jumps between two samples: SVG y grows downward, from 30 to 0.
  const step = [30, 30, 30, 0, 0, 0].map((y, i) => ({ seconds: i, x: 10 * i, y }));
  expect(linePath(step, 10, false)).toBe('M0 30 L10 30 L20 30 L30 0 L40 0 L50 0');
  const d = linePath(step);
  expect(d.startsWith('M0 30 C')).toBe(true);
  expect(d.endsWith(' 50 0')).toBe(true);
  // A cubic Bezier stays within its control points: no dip below zero or bulge above the peak.
  const ys = numbers(d).filter((_, i) => i % 2 === 1);
  expect(Math.min(...ys)).toBe(0);
  expect(Math.max(...ys)).toBe(30);
  for (const { x, y } of step) expect(d).toContain(`${x} ${y}`);
});

test('bucketed smooth lines follow the game clock and keep the exact ends', () => {
  const points = Array.from({ length: 101 }, (_, i) => ({
    seconds: 100 + i / 20,
    x: i,
    y: i % 2 ? 40 : 0,
  }));
  expect(smoothingBucket(5, 100, 4)).toBe(0.125);
  expect(smoothingBucket(80, 100, 4)).toBe(2);
  const d = linePath(points, 1);
  // Five whole seconds of samples become five means between the exact first and last points.
  expect(d.match(/C/g)).toHaveLength(6);
  expect(d.startsWith('M0 0 C')).toBe(true);
  expect(d.endsWith(' 100 0')).toBe(true);
  // Scrolling the window drops old samples but leaves the remaining buckets' means in place.
  const later = linePath(points.slice(20), 1);
  expect(later).toContain(d.split(' C')[3].split(' ').slice(-2).join(' '));
});

test('rowHealingShare prefers overlay healingShare over aggregate totalHealing and falls back for legacy feeds', () => {
  const rowA = { healing: 102, healingShare: 102 / 202 };
  const rowB = { healing: 100, healingShare: 100 / 202 };
  const shareA = rowHealingShare(rowA, 200);
  const shareB = rowHealingShare(rowB, 200);
  expect(shareA).toBeCloseTo(102 / 202, 9);
  expect(shareB).toBeCloseTo(100 / 202, 9);
  expect(shareA + shareB).toBeCloseTo(1.0, 9);

  // macOS / legacy rows without healingShare keep aggregate totalHealing division.
  expect(rowHealingShare({ healing: 150 }, 300)).toBeCloseTo(0.5, 9);
  expect(rowHealingShare({ healing: 0 }, 0)).toBe(0);
  expect(rowHealingShare({ healing: null }, 300)).toBeNull();
});
