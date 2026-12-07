import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { type OverlayStatus, overlayStatus, startOverlay, stopOverlay } from '../api';
import { errorText, i18n } from '../i18n';

export const useOverlayStore = defineStore('overlay', () => {
  const status = ref<OverlayStatus>({ state: 'stopped' });
  const failure = ref<unknown>(null);
  const busy = ref(false);

  const running = computed(() => status.value.state === 'running');
  const exitMessage = computed(() =>
    status.value.state === 'exited' ? status.value.message : null,
  );
  /** The last failure, in the current language. */
  const error = computed(() => (failure.value === null ? null : errorText(failure.value)));
  const label = computed(() => {
    const { t } = i18n.global;
    switch (status.value.state) {
      case 'running':
        return t('status.running');
      case 'stopped':
        return t('status.stopped');
      case 'exited':
        return status.value.code === null
          ? t('status.exited')
          : t('status.exitedWithCode', { code: status.value.code });
    }
  });

  async function refresh() {
    try {
      status.value = await overlayStatus();
    } catch (cause) {
      failure.value = cause;
    }
  }

  async function run(action: () => Promise<void>) {
    busy.value = true;
    failure.value = null;
    try {
      await action();
    } catch (cause) {
      failure.value = cause;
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
    // The overlay shows the same language as the GUI.
    start: () => run(() => startOverlay(i18n.global.locale.value)),
    stop: () => run(stopOverlay),
  };
});
