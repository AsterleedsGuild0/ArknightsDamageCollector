import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { type OverlayStatus, errorMessage, overlayStatus, startOverlay, stopOverlay } from '../api';

export const useOverlayStore = defineStore('overlay', () => {
  const status = ref<OverlayStatus>({ state: 'stopped' });
  const error = ref<string | null>(null);
  const busy = ref(false);

  const running = computed(() => status.value.state === 'running');
  const exitMessage = computed(() =>
    status.value.state === 'exited' ? status.value.message : null,
  );
  const label = computed(() => {
    switch (status.value.state) {
      case 'running':
        return 'Running';
      case 'stopped':
        return 'Stopped';
      case 'exited':
        return status.value.code === null ? 'Exited' : `Exited (${status.value.code})`;
    }
    return 'Unknown';
  });

  async function refresh() {
    try {
      status.value = await overlayStatus();
    } catch (cause) {
      error.value = errorMessage(cause);
    }
  }

  async function run(action: () => Promise<void>) {
    busy.value = true;
    error.value = null;
    try {
      await action();
    } catch (cause) {
      error.value = errorMessage(cause);
    } finally {
      busy.value = false;
      await refresh();
    }
  }

  return {
    status,
    error,
    busy,
    running,
    exitMessage,
    label,
    refresh,
    start: () => run(startOverlay),
    stop: () => run(stopOverlay),
  };
});
