import { exit, stderr } from 'node:process';
import { semver, version } from 'bun';

if (!semver.satisfies(version, '>=1.4.0')) {
  stderr.write(`gui/bun.lock requires Bun 1.4 or newer. Found ${version}. Check your PATH.\n`);
  exit(1);
}
