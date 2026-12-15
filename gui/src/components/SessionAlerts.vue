<script setup lang="ts">
import { mdiContentCopy } from '@mdi/js';
import { computed, shallowRef } from 'vue';
import { useI18n } from 'vue-i18n';
import { copyText, type OverlayExit } from '../api';
import { errorText } from '../i18n';
import { exitDiagnostic, reportText } from '../report';
import { useLiveStore } from '../stores/live';
import { useOverlayStore } from '../stores/overlay';

const { t } = useI18n();
const live = useLiveStore();
const overlay = useOverlayStore();
const copiedReport = shallowRef<{ exit: OverlayExit; error: unknown } | null>(null);

function isCurrentExit(exit: OverlayExit) {
  const current = overlay.reportableExit;
  return current?.id === exit.id && current.message === exit.message;
}

const reportCopyNote = computed(() => {
  const result = copiedReport.value;
  if (result === null || !isCurrentExit(result.exit)) return null;
  return result.error === null ? t('report.copied') : errorText(result.error);
});

async function copyExitReport() {
  const exit = overlay.reportableExit;
  if (exit === null) return;
  let error: unknown = null;
  try {
    await copyText(reportText(exit));
  } catch (cause) {
    error = cause;
  }
  if (isCurrentExit(exit)) copiedReport.value = { exit, error };
}

const snapshotWarning = computed(() => {
  if (overlay.exit) {
    return !overlay.failed && overlay.exit.message
      ? t('control.exited', { message: overlay.exit.message })
      : null;
  }
  return live.snapshot.phase !== 'error' ? live.snapshot.detail : null;
});

const errorMessages = computed(() => {
  const list: string[] = [];
  const push = (text: string | null | undefined) => {
    const clean = text?.trim();
    if (clean && !list.includes(clean)) list.push(clean);
  };
  // Keep a rejected toolbar command ahead of older snapshot diagnostics.
  push(overlay.error);
  push(live.error);
  // Status and the channel can arrive in either order. Never pair a new
  // troubleshooting report with diagnostics from the previous process.
  const exit = overlay.reportableExit;
  if (live.snapshot.phase === 'error' && (!exit || exit.id === live.snapshot.overlayId)) {
    const { diagnostic, detail } = live.snapshot;
    const label =
      diagnostic === 'silentExit'
        ? t('control.exitedSilently')
        : diagnostic
          ? t('live.diagnostics.' + diagnostic)
          : null;
    push([label, detail].filter(Boolean).join(' · '));
  } else if (exit) {
    const diagnostic = exitDiagnostic(exit);
    if (diagnostic) push(t('live.diagnostics.' + diagnostic));
  }
  push(exit?.message);
  return list;
});
</script>

<template>
  <!-- New command feedback must begin at the top even after scrolling a long warning. -->
  <v-container
    v-if="errorMessages.length || overlay.reportableExit || snapshotWarning"
    :key="overlay.error ?? live.error ?? ''"
    max-width="1120"
    class="session-alerts"
  >
    <v-alert
      v-if="errorMessages.length > 0 || overlay.reportableExit"
      type="error"
      variant="tonal"
      density="compact"
    >
      <template v-if="errorMessages.length > 0">
        <div v-for="message in errorMessages" :key="message">{{ message }}</div>
      </template>
      <div v-else>{{ t('control.exitedSilently') }}</div>
      <p v-if="overlay.reportableExit" class="text-caption mt-2">
        {{ t('report.contents') }}
      </p>
      <div v-if="overlay.reportableExit" class="d-flex align-center flex-wrap ga-2 mt-1">
        <v-btn :prepend-icon="mdiContentCopy" variant="text" size="small" @click="copyExitReport">
          {{ t('report.copy') }}
        </v-btn>
        <span v-if="reportCopyNote" class="text-caption">{{ reportCopyNote }}</span>
      </div>
    </v-alert>
    <v-alert v-if="snapshotWarning" type="warning" variant="tonal" density="compact">{{
      snapshotWarning
    }}</v-alert>
  </v-container>
</template>

<style scoped>
/* Keep feedback next to the toolbar without letting a long diagnostic
   push the workspace or the save bar out of a small window. */
.session-alerts {
  flex: none;
  max-height: 32vh;
  overflow: auto;
  overflow-wrap: anywhere;
  padding-block: 12px 0;
}
.session-alerts > .v-alert + .v-alert {
  margin-top: 8px;
}
</style>
