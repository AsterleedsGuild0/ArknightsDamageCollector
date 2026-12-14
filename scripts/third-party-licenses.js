// Writes the licenses of the dependencies compiled into the distributed programs: the Rust crates
// each program links for its target, and the packages the GUI's frontend bundles.
//
// Usage: bun scripts/third-party-licenses.js <output> <target>=<package>[,<package>]...
//
// Run after the build, which downloads the crates and installs gui/node_modules. Crates are
// taken from Cargo's resolution for each target, following normal dependencies only: build
// scripts and procedural macros run at build time and are not part of a program. Frontend
// packages are gui/package.json's `dependencies` and everything those depend on; a peer that is
// bundled, such as Vue, is one of those `dependencies` itself.
import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';

const root = resolve(import.meta.dir, '..');
const [output, ...builds] = Bun.argv.slice(2);
if (!output || builds.length === 0 || builds.some((build) => !/^[^=]+=[^=]+$/.test(build))) {
  console.error('usage: third-party-licenses.js <output> <target>=<package>[,<package>]...');
  process.exit(2);
}

/** name, version, license (SPDX expression, may be empty), repository, dir, by `name version`. */
const components = new Map();

function add(kind, name, version, license, repository, dir) {
  components.set(`${kind} ${name} ${version}`, {
    kind,
    name,
    version,
    license: license ?? '',
    repository: repository ?? '',
    dir,
  });
}

/** The commit a crate was published from, which Cargo records in the package. */
function revision(dir) {
  try {
    return JSON.parse(readFileSync(join(dir, '.cargo_vcs_info.json'))).git.sha1 ?? '';
  } catch {
    return '';
  }
}

for (const build of builds) {
  const [target, names] = build.split('=');
  const cargo = Bun.spawnSync(
    ['cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', target],
    { cwd: root, stderr: 'inherit' },
  );
  if (cargo.exitCode !== 0) throw new Error(`cargo metadata failed for ${target}`);
  const metadata = JSON.parse(cargo.stdout.toString());
  const packages = new Map(metadata.packages.map((item) => [item.id, item]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const members = new Set(metadata.workspace_members);
  const queue = names.split(',').map((name) => {
    const id = metadata.workspace_members.find((member) => packages.get(member).name === name);
    if (!id) throw new Error(`${name} is not a workspace package`);
    return id;
  });
  const seen = new Set(queue);
  while (queue.length > 0) {
    const id = queue.pop();
    const item = packages.get(id);
    if (!members.has(id)) {
      const dir = dirname(item.manifest_path);
      add('crate', item.name, item.version, item.license, item.repository, dir);
    }
    for (const dep of nodes.get(id).deps) {
      const linked =
        dep.dep_kinds.some((kind) => kind.kind === null) &&
        !packages.get(dep.pkg).targets.some((target) => target.kind.includes('proc-macro'));
      if (linked && !seen.has(dep.pkg)) {
        seen.add(dep.pkg);
        queue.push(dep.pkg);
      }
    }
  }
}

/** The installed package `name` as `from` resolves it, or null if it is not installed. */
function installed(name, from) {
  for (let dir = from; ; dir = dirname(dir)) {
    const candidate = join(dir, 'node_modules', name);
    try {
      return {
        dir: candidate,
        manifest: JSON.parse(readFileSync(join(candidate, 'package.json'))),
      };
    } catch {
      if (dir === dirname(dir)) return null;
    }
  }
}

const gui = join(root, 'gui');
const pending = Object.keys(JSON.parse(readFileSync(join(gui, 'package.json'))).dependencies).map(
  (name) => ({ name, from: gui, optional: false }),
);
const visited = new Set();
while (pending.length > 0) {
  const { name, from, optional } = pending.pop();
  const found = installed(name, from);
  if (!found) {
    // An optional dependency for another platform is not installed, and not bundled either.
    if (optional) continue;
    throw new Error(`${name} is not installed: run bun install --frozen-lockfile in gui/`);
  }
  if (visited.has(found.dir)) continue;
  visited.add(found.dir);
  const { manifest, dir } = found;
  const license = typeof manifest.license === 'string' ? manifest.license : manifest.license?.type;
  const repository = manifest.repository?.url ?? manifest.repository;
  add('package', manifest.name, manifest.version, license, repository, dir);
  for (const [field, optional] of [
    ['dependencies', false],
    ['optionalDependencies', true],
  ]) {
    for (const dependency of Object.keys(manifest[field] ?? {})) {
      pending.push({ name: dependency, from: dir, optional });
    }
  }
}

/**
 * License, copyright and notice files anywhere in the package at `dir`: one may cover only part
 * of it, as `src/unicode_tables/LICENSE-UNICODE` does in `regex-syntax`. Source files of such a
 * name, other packages and test data are passed over.
 */
function notices(dir) {
  const found = [];
  for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
    a.name.localeCompare(b.name),
  )) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!['node_modules', 'tests', '.git'].includes(entry.name)) found.push(...notices(path));
    } else if (
      entry.isFile() &&
      /^(licen[sc]e|copying|copyright|notice|unlicense)/i.test(entry.name) &&
      !/\.(rs|[cm]?[jt]s|json)$/i.test(entry.name)
    ) {
      found.push(path);
    }
  }
  return found;
}

const sorted = [...components.values()].sort(
  (a, b) =>
    a.kind.localeCompare(b.kind) ||
    a.name.localeCompare(b.name) ||
    a.version.localeCompare(b.version),
);
/** Identical texts, such as the Apache License, are printed once for all that use them. */
const texts = new Map();
const index = [];
/** Components whose package ships no license file: only the license it states is known here. */
const bare = [];
for (const component of sorted) {
  const label = `${component.name} ${component.version}`;
  const files = notices(component.dir);
  if (!component.license && files.length === 0) {
    throw new Error(`${label} states no license and ships no license file`);
  }
  if (files.length === 0) {
    const commit = revision(component.dir);
    bare.push(
      `${label}: ${component.license}` +
        (component.repository ? `, ${component.repository}` : '') +
        (commit ? `, revision ${commit}` : ''),
    );
  }
  index.push(
    `${component.kind === 'crate' ? 'Rust crate' : 'npm package'}: ${label} (${component.license || 'see its license file'})`,
  );
  for (const file of files) {
    const text = readFileSync(file, 'utf8').replaceAll('\r\n', '\n').trim();
    if (text === '') continue;
    const users = texts.get(text) ?? [];
    users.push(label);
    texts.set(text, users);
  }
}

const rule = '='.repeat(78);
const parts = [
  'Licenses of the third-party software compiled into these programs.',
  'Generated by scripts/third-party-licenses.js for: ' + builds.join(' '),
  '',
  'Each component is listed with the license its package states, followed by the',
  'license, copyright and notice files the packages ship. A text shared by several',
  'components appears once. See THIRD-PARTY-NOTICES.txt for material that is not a',
  'package dependency.',
  '',
  ...index,
];
if (bare.length > 0) {
  parts.push(
    '',
    'The packages of the following components ship no license file, so their license',
    'texts and copyright notices are NOT reproduced below. Each is under the license',
    'named here; its text is in its repository, at the revision it was published from',
    'where the package records one.',
    '',
    ...bare,
  );
}
for (const [text, users] of texts) {
  parts.push('', rule, users.join(', '), rule, '', text);
}
writeFileSync(output, parts.join('\n') + '\n');
console.log(
  `${output}: ${sorted.length} components, ${texts.size} license texts, ${bare.length} without a license file`,
);
for (const line of bare) console.log(`  no license file: ${line}`);
