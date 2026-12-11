<script setup lang="ts">
import { computed } from 'vue';
import { ranges } from '../overlayConfig';

const props = defineProps<{ field: keyof typeof ranges; label: string }>();
const value = defineModel<number>({ required: true });
const display = computed(() => {
  if (props.field === 'scale') return `${Number(value.value.toFixed(2))}×`;
  if (props.field === 'opacity') return `${Math.round(value.value * 100)}%`;
  return value.value;
});
</script>

<template>
  <v-slider v-model="value" v-bind="ranges[field]" :label="label" hide-details>
    <template #append>{{ display }}</template>
  </v-slider>
</template>
