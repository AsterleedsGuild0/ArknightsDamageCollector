import { expect, mock, test } from 'bun:test';
import { createPinia, setActivePinia } from 'pinia';
import { nextTick, ref } from 'vue';
import { useLiveSorting, useRetention } from '../src/liveControls';

let platform;
let deliver;
let starts;
mock.module('@tauri-apps/api/core', () => ({
  Channel: class {
    constructor(callback) {
      this.onmessage = callback;
    }
  },
  invoke: async (command, args) => {
    if (command === 'runtime_capabilities')
      return { nativeStats: true, autoStart: platform === 'macos', platform };
    if (command === 'subscribe_live') deliver = args.onEvent.onmessage;
    if (command === 'overlay_status') return { state: 'stopped' };
    if (command === 'start_overlay') starts++;
  },
}));
const { useLiveStore } = await import('../src/stores/live');
const { reportText } = await import('../src/report');
const { i18n, errorText } = await import('../src/i18n');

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
