import vue from '@vitejs/plugin-vue';
import { defineConfig } from 'vite';
import vuetify from 'vite-plugin-vuetify';

// Tauri serves the dev server at a fixed port and embeds `dist` in release builds.
export default defineConfig({
  plugins: [vue(), vuetify({ autoImport: true })],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**'] },
  },
  build: { target: 'es2022' },
});
