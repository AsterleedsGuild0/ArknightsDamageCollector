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
  // Tauri serves the bundle from the app itself, so one large chunk costs no download.
  build: { target: 'es2022', chunkSizeWarningLimit: 1024 },
  // vue-i18n: only the Composition API is used, without its built-in components.
  define: { __VUE_I18N_LEGACY_API__: 'false', __VUE_I18N_FULL_INSTALL__: 'false' },
});
