<script setup lang="ts">
import { mdiCircle } from '@mdi/js';

defineProps<{ label: string }>();
const color = defineModel<string>({ required: true });

function update(value: unknown) {
  // A string input keeps Vuetify's output hexadecimal; opaque colors can arrive without alpha.
  if (typeof value === 'string')
    color.value = (value.length === 7 ? `${value}FF` : value).toUpperCase();
}
</script>

<template>
  <v-menu :close-on-content-click="false" location="bottom start">
    <template #activator="{ props }">
      <v-btn v-bind="props" variant="tonal" class="text-none">
        <template #prepend><v-icon :icon="mdiCircle" :color="color" /></template>
        {{ label }} · {{ color }}
      </v-btn>
    </template>
    <v-color-picker
      :model-value="color"
      mode="hexa"
      :modes="['hexa']"
      @update:model-value="update"
    />
  </v-menu>
</template>
