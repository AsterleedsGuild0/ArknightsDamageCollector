import { defineStore } from 'pinia';
import { computed, ref, watch } from 'vue';
import {
  type OverlayStatus,
  overlayStatus,
  setOverlayLanguage,
  startOverlay,
  stopOverlay,
} from '../api';
import { errorText, i18n } from '../i18n';

export const useOverlayStore = defineStore('overlay', () => {
  const status = ref<OverlayStatus>({ state: 'stopped' });
  const failure = ref<unknown>(null);
  const busy = ref(false);
  let refreshRequest = 0;
  let acceptedRefresh = 0;

  const running = computed(() => status.value.state === 'running');
  /** The overlay's exit, once it has exited on its own. */
  const exit = computed(() => (status.value.state === 'exited' ? status.value : null));
  /** The overlay exited with an error, which its troubleshooting report helps with. */
  const failed = computed(() => exit.value !== null && exit.value.code !== 0);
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

  // Polls can overlap the refresh after Start or Stop. A late response must not roll back
  // the status or report an error from a refresh we have already passed.
  function acceptRefresh(request: number) {
    if (request < acceptedRefresh) return false;
    acceptedRefresh = request;
    return true;
  }

  async function refresh() {
    const request = ++refreshRequest;
    try {
      const next = await overlayStatus();
      if (acceptRefresh(request)) status.value = next;
    } catch (cause) {
      if (acceptRefresh(request)) failure.value = cause;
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

  // The overlay shows the GUI's language. Every switch goes to the backend, which passes it on to
  // a running overlay, also one still starting; it stays out of `busy`, which Start and Stop own.
  watch(
    () => i18n.global.locale.value,
    (locale) => {
      setOverlayLanguage(locale).catch((cause: unknown) => {
        failure.value = cause;
      });
    },
  );

  return {
    status,
    error,
    busy,
    running,
    exit,
    failed,
    label,
    refresh,
    // The overlay starts in the GUI's language and follows it while running.
    start: () => run(() => startOverlay(i18n.global.locale.value)),
    stop: () => run(stopOverlay),
  };
});
