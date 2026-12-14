import { expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dir, '../..');

/** The generated file for the GUI built for `target`. Needs Cargo's downloaded crates. */
function generate(target) {
  const dir = mkdtempSync(join(tmpdir(), 'adc-licenses-'));
  try {
    const output = join(dir, 'THIRD-PARTY-LICENSES.txt');
    const run = spawnSync(
      'bun',
      ['scripts/third-party-licenses.js', output, `${target}=arknights-damage-gui`],
      { cwd: root, encoding: 'utf8' },
    );
    if (run.status !== 0) throw new Error(run.stderr);
    return readFileSync(output, 'utf8');
  } finally {
    rmSync(dir, { recursive: true });
  }
}

// The same crates on every host: Cargo resolves for the named target, not for this machine.
test('includes a license that covers part of a crate, from below its root', () => {
  const text = generate('x86_64-pc-windows-msvc');
  // regex-syntax ships the license of its Unicode tables as src/unicode_tables/LICENSE-UNICODE.
  expect(text).toMatch(/^Rust crate: regex-syntax /m);
  expect(text).toContain('UNICODE, INC. LICENSE AGREEMENT - DATA FILES AND SOFTWARE');
  expect(text).toContain('Copyright © 1991-2018 Unicode, Inc. All rights reserved.');
  expect(text).toContain(
    'Permission is hereby granted, free of charge, to any person obtaining\n' +
      'a copy of the Unicode data files and any associated documentation',
  );
});

test('names the dependencies whose packages ship no license text', () => {
  const text = generate('x86_64-pc-windows-msvc');
  const section = text.slice(text.indexOf('NOT reproduced below'), text.indexOf('='.repeat(78)));
  expect(section).toMatch(/^webview2-com \S+: MIT, https:\/\/\S+, revision [0-9a-f]{40}$/m);
});
