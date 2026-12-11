<script setup lang="ts">
import { mdiPause, mdiPlay, mdiOpenInNew } from '@mdi/js';
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useLiveStore } from '../stores/live';
import { useOverlayStore } from '../stores/overlay';

const { t, locale } = useI18n();
const live = useLiveStore();
const overlay = useOverlayStore();
const metric = ref<'damage' | 'healing'>('damage');
const rows = computed(() =>
  metric.value === 'damage'
    ? live.snapshot.rows
    : [...live.snapshot.rows].sort(
        (a, b) => (b.healing ?? -1) - (a.healing ?? -1) || a.id.localeCompare(b.id),
      ),
);
const resume = computed(() => ['paused', 'error'].includes(live.snapshot.phase));
const numberFormat = computed(
  () =>
    new Intl.NumberFormat(locale.value, {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    }),
);
const timeFormat = computed(
  () =>
    new Intl.DateTimeFormat(locale.value, {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
      hour12: false,
    }),
);
const number = (value: number | null) => (value === null ? '—' : numberFormat.value.format(value));
const observed = computed(() =>
  live.snapshot.observedAt === null ? '—' : timeFormat.value.format(live.snapshot.observedAt),
);
const errorBanner = computed(() => {
  if (live.error) return live.error;
  if (overlay.error) return overlay.error;
  if (overlay.exitMessage && overlay.exitMessage !== live.snapshot.detail)
    return overlay.exitMessage;
  return null;
});
</script>

<template>
  <v-card :title="t('live.title')" class="mb-4">
    <v-card-text>
      <div class="d-flex align-center flex-wrap ga-3 mb-5">
        <v-chip :color="live.snapshot.phase === 'live' ? 'success' : undefined">{{
          live.label
        }}</v-chip>
        <span v-if="live.snapshot.round !== null" class="text-medium-emphasis">
          {{ t('live.group', { number: live.snapshot.round })
          }}<template v-if="live.snapshot.groupState">
            · {{ t(`live.groups.${live.snapshot.groupState}`) }}</template
          >
        </span>
        <span class="text-medium-emphasis">{{ t('live.updated', { time: observed }) }}</span>
      </div>
      <div class="live-metrics">
        <div>
          <div class="text-medium-emphasis">{{ t('live.total') }}</div>
          <div class="text-h4 metric-value">{{ number(live.snapshot.total) }}</div>
        </div>
        <div>
          <div class="text-medium-emphasis">{{ t('live.average') }}</div>
          <div class="text-h4 metric-value">{{ number(live.snapshot.averageDps) }}</div>
        </div>
        <div>
          <div class="text-medium-emphasis">{{ t('live.seconds') }}</div>
          <div class="text-h4 metric-value">{{ number(live.snapshot.gameSeconds) }}</div>
        </div>
        <div>
          <div class="text-medium-emphasis">{{ t('live.healing') }}</div>
          <div class="text-h4 metric-value">{{ number(live.snapshot.totalHealing) }}</div>
        </div>
        <div>
          <div class="text-medium-emphasis">{{ t('live.averageHps') }}</div>
          <div class="text-h4 metric-value">{{ number(live.snapshot.averageHps) }}</div>
        </div>
        <div>
          <div class="text-medium-emphasis">{{ t('live.recentHps') }}</div>
          <div class="text-h4 metric-value">{{ number(live.snapshot.recentHps) }}</div>
        </div>
      </div>
      <v-alert
        v-if="live.snapshot.detail"
        :type="live.snapshot.phase === 'error' ? 'error' : 'warning'"
        variant="tonal"
        class="mt-4"
        >{{ live.snapshot.detail }}</v-alert
      >
      <v-alert v-if="errorBanner" type="error" variant="tonal" class="mt-4">
        {{ errorBanner }}
      </v-alert>
    </v-card-text>
    <v-card-actions class="px-4 pb-4">
      <v-btn
        v-if="!overlay.running"
        :prepend-icon="mdiPlay"
        variant="flat"
        color="primary"
        :disabled="overlay.busy"
        :loading="overlay.busy"
        @click="live.start"
        >{{ t('live.start') }}</v-btn
      >
      <v-btn
        v-else
        :prepend-icon="resume ? mdiPlay : mdiPause"
        variant="flat"
        color="primary"
        :loading="live.busy"
        @click="live.action(resume ? 'resume' : 'pause')"
      >
        {{ t(resume ? 'live.resume' : 'live.pause') }}
      </v-btn>
      <v-btn
        :prepend-icon="mdiOpenInNew"
        variant="tonal"
        :disabled="!overlay.running || live.busy"
        @click="live.action('showGame')"
        >{{ t('live.showGame') }}</v-btn
      >
    </v-card-actions>
  </v-card>
  <v-card>
    <v-tabs v-model="metric">
      <v-tab value="damage">{{ t('live.damageTab') }}</v-tab>
      <v-tab value="healing">{{ t('live.healingTab') }}</v-tab>
    </v-tabs>
    <v-divider />
    <v-alert
      v-if="
        metric === 'healing' && live.snapshot.rows.length > 0 && live.snapshot.totalHealing === null
      "
      type="info"
      variant="tonal"
      class="ma-4"
      >{{ t('live.healingUnavailable') }}</v-alert
    >
    <v-table hover density="comfortable" class="live-table">
      <thead>
        <tr>
          <th>{{ t('live.operator') }}</th>
          <th>{{ t(metric === 'damage' ? 'live.total' : 'live.healing') }}</th>
          <th>{{ t(metric === 'damage' ? 'live.average' : 'live.averageHps') }}</th>
          <th>{{ t(metric === 'damage' ? 'live.recent' : 'live.recentHps') }}</th>
          <template v-if="metric === 'damage'">
            <th>{{ t('live.physical') }}</th>
            <th>{{ t('live.arts') }}</th>
            <th>{{ t('live.trueDamage') }}</th>
            <th>{{ t('live.elemental') }}</th>
          </template>
        </tr>
      </thead>
      <tbody>
        <tr v-for="row in rows" :key="row.id">
          <td :title="row.id">{{ row.name }}</td>
          <td>{{ number(metric === 'damage' ? row.total : row.healing) }}</td>
          <td>{{ number(metric === 'damage' ? row.averageDps : row.averageHps) }}</td>
          <td>{{ number(metric === 'damage' ? row.recentDps : row.recentHps) }}</td>
          <template v-if="metric === 'damage'">
            <td>{{ number(row.physical) }}</td>
            <td>{{ number(row.arts) }}</td>
            <td>{{ number(row.trueDamage) }}</td>
            <td>{{ number(row.elemental) }}</td>
          </template>
        </tr>
        <tr v-if="live.snapshot.rows.length === 0">
          <td :colspan="metric === 'damage' ? 8 : 4" class="text-center text-medium-emphasis py-10">
            {{ t('live.empty') }}
          </td>
        </tr>
      </tbody>
    </v-table>
    <v-divider />
    <v-card-text class="text-medium-emphasis">{{ t('live.note') }}</v-card-text>
  </v-card>
</template>

<style scoped>
.live-metrics {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 24px;
}
.metric-value,
.live-table {
  font-variant-numeric: tabular-nums;
}
.metric-value {
  margin-top: 8px;
}
.live-table th,
.live-table td {
  white-space: nowrap;
}
.live-table td:not(:first-child),
.live-table th:not(:first-child) {
  text-align: right;
}
@media (max-width: 760px) {
  .live-metrics {
    gap: 12px;
  }
  .metric-value {
    font-size: 1.5rem !important;
  }
}
</style>
