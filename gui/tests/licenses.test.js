import { beforeAll, expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { env } from 'node:process';

const root = resolve(import.meta.dir, '../..');

/**
 * The generated file for the GUI built for this host. Cargo runs offline, so the test needs the
 * crates a host build of the GUI downloads and never fetches any itself.
 */
function generate() {
  const rustc = spawnSync('rustc', ['-vV'], { encoding: 'utf8' });
  const target = /^host: (.+)$/m.exec(rustc.stdout)?.[1];
  if (!target) throw new Error('rustc did not report its host');
  const dir = mkdtempSync(join(tmpdir(), 'adc-licenses-'));
  try {
    const output = join(dir, 'THIRD-PARTY-LICENSES.txt');
    const run = spawnSync(
      'bun',
      ['scripts/third-party-licenses.js', output, `${target}=arknights-damage-gui`],
      { cwd: root, encoding: 'utf8', env: { ...env, CARGO_NET_OFFLINE: 'true' } },
    );
    if (run.status !== 0) throw new Error(run.stderr);
    return readFileSync(output, 'utf8');
  } finally {
    rmSync(dir, { recursive: true });
  }
}

// Generated once for both tests. Reading a few hundred packages takes several seconds on
// Windows, so this setup alone gets a longer limit than Bun's 5 seconds.
let text;
beforeAll(() => {
  text = generate();
}, 120_000);

// Both crates are dependencies of the GUI on every supported host.
test('includes a license that covers part of a crate, from below its root', () => {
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
  const section = text.slice(text.indexOf('NOT reproduced below'), text.indexOf('='.repeat(78)));
  expect(section).toMatch(
    /^alloc-stdlib \S+: BSD-3-Clause, https:\/\/\S+, revision [0-9a-f]{40}$/m,
  );
});
