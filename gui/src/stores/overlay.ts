import { defineStore } from 'pinia';
import { computed, ref, watch } from 'vue';
import {
  type OverlayStatus,
  overlayStatus,
  setOverlayEdit,
  setOverlayLanguage,
  startOverlay,
  stopOverlay,
} from '../api';
import { errorText, i18n } from '../i18n';

export const useOverlayStore = defineStore('overlay', () => {
  const status = ref<OverlayStatus>({ state: 'stopped' });
  const failure = ref<unknown>(null);
  const busy = ref(false);
  const changingEdit = ref(false);

  const running = computed(() => status.value.state === 'running');
  const editing = computed(() => status.value.state === 'running' && status.value.editing);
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

  async function setEdit(on: boolean) {
    if (!running.value || busy.value || changingEdit.value) return;
    changingEdit.value = true;
    failure.value = null;
    try {
      await setOverlayEdit(on);
    } catch (cause) {
      failure.value = cause;
    } finally {
      await refresh();
      changingEdit.value = false;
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
    editing,
    changingEdit,
    setEdit,
    exitMessage,
    label,
    refresh,
    // The overlay starts in the GUI's language and follows it while running.
    start: () => run(() => startOverlay(i18n.global.locale.value)),
    stop: () => run(stopOverlay),
  };
});
