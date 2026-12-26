import { defineStore } from 'pinia';
import { ref } from 'vue';
import {
  type CommandError,
  type CurrentOperatorTable,
  type OperatorTable,
  operatorTable,
  saveOperators,
} from '../api';
import { useSettingsStore } from './settings';

/** MAA's `battle_data.json` from GitHub, then the same file through jsDelivr. */
export const SOURCES = [
  'https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main/resource/battle_data.json',
  'https://cdn.jsdelivr.net/gh/MaaAssistantArknights/MaaResource@main/resource/battle_data.json',
];

/** A source that does not answer in time gives way to the next one. */
const TIMEOUT_MS = 20_000;
/** The backend refuses a larger table (`operators::MAX_BYTES`); stop receiving one early. */
const MAX_BYTES = 8 * 1024 * 1024;

export type UpdateOutcome =
  | { kind: 'updated' | 'upToDate'; url: string }
  | { kind: 'failed'; failures: { url: string; cause: unknown }[] };

async function download(url: string): Promise<string> {
  // `no-cache` makes the WebView check a cached copy with the server (with its own ETag) instead
  // of reusing it: jsDelivr lets browsers keep the file for a week.
  const response = await fetch(url, { cache: 'no-cache', signal: AbortSignal.timeout(TIMEOUT_MS) });
  if (!response.ok) throw new Error(`HTTP ${response.status} ${response.statusText}`.trim());
  if (!response.body) return '';
  // A reader rather than `for await`: WebKit iterates streams only in recent versions.
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let received = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return text + decoder.decode();
    received += value.byteLength;
    if (received > MAX_BYTES) {
      void reader.cancel();
      // Carries the backend's kind for such a table, so it shows in the user's language.
      throw Object.assign(new Error('Larger than 8 MiB'), {
        kind: 'operatorsTooLarge',
      } satisfies CommandError);
    }
    text += decoder.decode(value, { stream: true });
  }
}

/**
 * The operator name table: which one the overlay uses, and updates from MAA's data. Sources are
 * tried in order, the custom URL from the saved settings last; the first one that yields a table
 * wins. A running overlay keeps the names it started with.
 */
export const useOperatorsStore = defineStore('operators', () => {
  const settings = useSettingsStore();
  const table = ref<OperatorTable | null>(null);
  /** Damaged tables the overlay passes over. */
  const skipped = ref<CurrentOperatorTable['skipped']>([]);
  /** Why the current table could not be read. */
  const failure = ref<unknown>(null);
  const outcome = ref<UpdateOutcome | null>(null);
  const updating = ref(false);

  async function load() {
    try {
      ({ table: table.value, skipped: skipped.value } = await operatorTable());
      failure.value = null;
    } catch (cause) {
      failure.value = cause;
    }
  }

  async function update() {
    if (updating.value) return;
    updating.value = true;
    const custom = settings.saved?.operatorsUrl.trim();
    const failures: { url: string; cause: unknown }[] = [];
    try {
      for (const url of custom ? [...SOURCES, custom] : SOURCES) {
        try {
          const saved = await saveOperators(await download(url));
          outcome.value = { kind: saved.changed ? 'updated' : 'upToDate', url };
          // The validated download is now the first usable table, even if unchanged.
          table.value = saved.table;
          skipped.value = [];
          failure.value = null;
          return;
        } catch (cause) {
          failures.push({ url, cause });
        }
      }
      outcome.value = { kind: 'failed', failures };
    } finally {
      updating.value = false;
    }
  }

  return { table, skipped, failure, outcome, updating, load, update };
});
