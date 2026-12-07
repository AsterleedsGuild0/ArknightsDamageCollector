import js from '@eslint/js';
import { defineConfigWithVueTs, vueTsConfigs } from '@vue/eslint-config-typescript';
import pluginVue from 'eslint-plugin-vue';
import globals from 'globals';

// Formatting belongs to oxfmt; ESLint only checks correctness.
export default defineConfigWithVueTs(
  { ignores: ['dist', 'node_modules', 'src-tauri'] },
  js.configs.recommended,
  pluginVue.configs['flat/essential'],
  vueTsConfigs.recommendedTypeChecked,
  {
    languageOptions: { globals: globals.browser },
    rules: {
      '@typescript-eslint/consistent-type-imports': ['error', { prefer: 'type-imports' }],
    },
  },
  { files: ['**/*.js'], extends: [vueTsConfigs.disableTypeChecked] },
);
