import { Channel } from '@tauri-apps/api/core';
import { defineStore } from 'pinia';
import { computed, ref, shallowRef } from 'vue';
import { liveAction, runtimeCapabilities, subscribeLive, type LiveSnapshot } from '../api';
import { errorText, i18n } from '../i18n';
import { useOverlayStore } from './overlay';

export const useLiveStore = defineStore('live', () => {
  const nativeStats = ref(false);
  const snapshot = shallowRef<LiveSnapshot>({
    phase: 'stopped',
    detail: null,
    revision: 0,
    observedAt: null,
    gameSeconds: null,
    round: null,
    groupState: null,
    total: null,
    averageDps: null,
    totalHealing: null,
    averageHps: null,
    recentHps: null,
    rows: [],
    board: null,
  });
  const failure = ref<unknown>(null);
  const busy = ref(false);
  const error = computed(() => (failure.value === null ? null : errorText(failure.value)));
  const label = computed(() => i18n.global.t(`live.phases.${snapshot.value.phase}`));
  let channel: Channel<LiveSnapshot> | undefined;

  async function load() {
    nativeStats.value = (await runtimeCapabilities()).nativeStats;
  }

  async function connect() {
    if (!nativeStats.value || channel) return;
    channel = new Channel<LiveSnapshot>((value) => {
      if (value.revision >= snapshot.value.revision) snapshot.value = value;
    });
    try {
      await subscribeLive(channel);
      await useOverlayStore().refresh();
      if (!useOverlayStore().running) await useOverlayStore().start();
    } catch (cause) {
      channel = undefined;
      failure.value = cause;
    }
  }

  async function action(value: 'pause' | 'resume' | 'showGame') {
    if (busy.value) return;
    busy.value = true;
    failure.value = null;
    try {
      await liveAction(value);
    } catch (cause) {
      failure.value = cause;
    } finally {
      busy.value = false;
    }
  }

  return { nativeStats, snapshot, error, label, busy, load, connect, action };
});
