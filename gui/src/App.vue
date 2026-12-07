<script setup lang="ts">
import { mdiChartBar, mdiCog, mdiMenu, mdiPlayCircleOutline } from '@mdi/js';
import { computed, onMounted, onUnmounted, ref } from 'vue';
import ControlPage from './pages/ControlPage.vue';
import SettingsPage from './pages/SettingsPage.vue';
import { useOverlayStore } from './stores/overlay';
import { useSettingsStore } from './stores/settings';

const pages = [
  { id: 'control', title: 'Overlay', icon: mdiPlayCircleOutline, component: ControlPage },
  { id: 'settings', title: 'Settings', icon: mdiCog, component: SettingsPage },
] as const;
type PageId = (typeof pages)[number]['id'];

const current = ref<PageId>('control');
const rail = ref(false);
const page = computed(() => pages.find((item) => item.id === current.value) ?? pages[0]);

const overlay = useOverlayStore();
const settings = useSettingsStore();

let timer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  void settings.load();
  void overlay.refresh();
  // The overlay can exit on its own (game closed, collector failure); keep the status current.
  timer = setInterval(() => void overlay.refresh(), 1000);
});
onUnmounted(() => clearInterval(timer));
</script>

<template>
  <v-app>
    <v-navigation-drawer permanent :rail="rail">
      <v-list nav>
        <v-list-item
          :prepend-icon="mdiChartBar"
          title="Arknights Damage"
          subtitle="Garrison protocol"
        />
      </v-list>
      <v-divider />
      <v-list nav>
        <v-list-item
          v-for="item in pages"
          :key="item.id"
          :prepend-icon="item.icon"
          :title="item.title"
          :active="item.id === current"
          color="primary"
          @click="current = item.id"
        />
      </v-list>
    </v-navigation-drawer>

    <v-app-bar>
      <template #prepend>
        <v-app-bar-nav-icon :icon="mdiMenu" @click="rail = !rail" />
      </template>
      <v-app-bar-title>{{ page.title }}</v-app-bar-title>
      <template #append>
        <v-chip :color="overlay.running ? 'primary' : undefined" class="mr-4">
          {{ overlay.label }}
        </v-chip>
      </template>
    </v-app-bar>

    <v-main>
      <v-container max-width="880">
        <component :is="page.component" />
      </v-container>
    </v-main>
  </v-app>
</template>
