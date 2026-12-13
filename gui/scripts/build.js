import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
} from 'node:fs';
import { join } from 'node:path';
import { cwd } from 'node:process';
import { build } from 'vite';

/**
 * @param {string} source
 * @param {string} destination
 */
function publish(source, destination) {
  const pending = new Map(
    readdirSync(source, { withFileTypes: true }).map((entry) => [entry.name, entry]),
  );
  for (const current of readdirSync(destination, { withFileTypes: true })) {
    const next = pending.get(current.name);
    const output = join(destination, current.name);
    if (!next || current.isDirectory() !== next.isDirectory()) {
      rmSync(output, { recursive: true });
      continue;
    }

    const input = join(source, next.name);
    if (next.isDirectory()) {
      publish(input, output);
    } else if (
      statSync(input).size !== statSync(output).size ||
      !readFileSync(input).equals(readFileSync(output))
    ) {
      renameSync(input, output);
    }
    pending.delete(next.name);
  }

  for (const name of pending.keys()) {
    renameSync(join(source, name), join(destination, name));
  }
}

// Build away from dist: Tauri's Rust compiler inputs must keep their mtimes when bytes match.
const root = cwd();
const dist = join(root, 'dist');
const staging = mkdtempSync(join(root, '.dist-'));
try {
  await build({ build: { outDir: staging } });
  mkdirSync(dist, { recursive: true });
  publish(staging, dist);
} finally {
  rmSync(staging, { recursive: true });
}
