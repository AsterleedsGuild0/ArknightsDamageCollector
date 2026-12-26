"""Invalidate macOS frontend check caches for inputs the tools do not track."""

import hashlib
import sys
from pathlib import Path


def invalidate(cache, name, key):
    stamp = cache / (name + '.sha256')
    if not stamp.is_file() or stamp.read_bytes() != key:
        (cache / name).unlink(missing_ok=True)
        stamp.write_bytes(key)


def prepare(cache, versions):
    cache.mkdir(parents=True, exist_ok=True)
    inputs = hashlib.sha256(versions.encode())
    for name in ('bun.lock', 'package.json', 'tsconfig.json'):
        inputs.update(hashlib.sha256(Path(name).read_bytes()).digest())
    invalidate(cache, 'vue.tsbuildinfo', inputs.digest())

    # ESLint's per-file cache cannot see changes to types imported by unchanged files.
    for path in [Path('eslint.config.js'), Path('vite.config.ts'), *sorted(Path('src').rglob('*'))]:
        if path.is_file():
            inputs.update(str(path).encode())
            inputs.update(hashlib.sha256(path.read_bytes()).digest())
    invalidate(cache, 'eslint', inputs.digest())


if __name__ == '__main__':
    prepare(Path(sys.argv[1]), sys.argv[2])
