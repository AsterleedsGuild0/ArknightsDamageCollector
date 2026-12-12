import hashlib
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from build_bridge import build_key, restore


class BridgeCache(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.source = root / 'main.swift'
        self.source.write_text('print(1)')
        self.args = ['-O', str(self.source)]
        self.tools = ['swiftc', 'SDK', 'Swift 6', '26.5']
        self.key = build_key(self.args, self.tools)
        self.previous = root / 'NativeBridge'
        self.previous.write_bytes(b'original')
        self.output = root / 'candidate'
        self.stamp = root / 'bridge.sha256'
        digest = hashlib.sha256(b'original').hexdigest()
        self.stamp.write_text(f'{self.key} {digest}\n')

    def test_matching_input_restores_executable_copy(self):
        self.assertTrue(restore(self.previous, self.stamp, self.key, self.output))
        self.assertEqual(self.output.read_bytes(), b'original')
        self.assertTrue(os.access(self.output, os.X_OK))
        self.assertFalse(self.output.samefile(self.previous))

    def test_changed_source_flags_or_sdk_prevent_reuse(self):
        keys = [build_key(['-Onone', str(self.source)], self.tools),
                build_key(self.args, self.tools[:-1] + ['27.0'])]
        self.source.write_text('print(2)')
        keys.append(build_key(self.args, self.tools))
        for key in keys:
            self.assertFalse(restore(self.previous, self.stamp, key, self.output))
            self.assertFalse(self.output.exists())

    def test_modified_bridge_is_not_kept_in_staging(self):
        self.previous.write_bytes(b'modified')
        self.assertFalse(restore(self.previous, self.stamp, self.key, self.output))
        self.assertFalse(self.output.exists())
        self.assertEqual(self.previous.read_bytes(), b'modified')

    def test_missing_or_incomplete_stamp_prevents_reuse(self):
        self.stamp.unlink()
        self.assertFalse(restore(self.previous, self.stamp, self.key, self.output))
        self.stamp.write_text(self.key)
        self.assertFalse(restore(self.previous, self.stamp, self.key, self.output))
        self.assertFalse(self.output.exists())


class FrontendCache(unittest.TestCase):
    def prepare(self):
        script = Path(__file__).resolve().with_name('frontend_cache.py')
        subprocess.run([sys.executable, '-B', script, self.cache, '1.4'], cwd=self.gui, check=True)

    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.gui = Path(directory.name)
        self.cache = self.gui / 'node_modules/.cache/adc-macos'
        for name in ('bun.lock', 'package.json', 'tsconfig.json', 'eslint.config.js', 'vite.config.ts'):
            (self.gui / name).write_text('{}')
        (self.gui / 'src').mkdir()
        self.source = self.gui / 'src/types.ts'
        self.source.write_text('export type Value = string;')
        self.prepare()
        self.types = self.cache / 'vue.tsbuildinfo'
        self.lint = self.cache / 'eslint'
        self.types.touch()
        self.lint.touch()

    def test_unchanged_then_changed_imported_type(self):
        self.prepare()
        self.assertTrue(self.types.exists() and self.lint.exists())
        self.source.write_text('export type Value = number;')
        self.prepare()
        self.assertTrue(self.types.exists())
        self.assertFalse(self.lint.exists())

    def test_lockfile_change_invalidates_both_checks(self):
        (self.gui / 'bun.lock').write_text('{"lockfileVersion": 1}')
        self.prepare()
        self.assertFalse(self.types.exists())
        self.assertFalse(self.lint.exists())


if __name__ == '__main__':
    unittest.main()
