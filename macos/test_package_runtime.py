import hashlib
import json
import os
from pathlib import Path
import plistlib
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from app_version import normalize_app_version, normalize_release_tag
from publish_runtime import publish


class AppVersionNormalization(unittest.TestCase):
    def test_strips_leading_zeros_and_preserves_all_zero_components(self):
        self.assertEqual(normalize_release_tag('v01.2.3'), '1.2.3')
        self.assertEqual(normalize_release_tag('pre1.02.003'), '1.2.3')
        self.assertEqual(normalize_release_tag('v00.000.0'), '0.0.0')
        self.assertEqual(normalize_release_tag('v1.2.3'), '1.2.3')
        self.assertEqual(normalize_release_tag('pre1.2.3'), '1.2.3')

    def test_rejects_u64_overflow_without_injecting_invalid_semver(self):
        self.assertIsNone(normalize_release_tag('v18446744073709551616.0.0'))
        self.assertIsNone(normalize_app_version('18446744073709551616.0.0'))
        self.assertEqual(
            normalize_release_tag('v18446744073709551615.0.0'),
            '18446744073709551615.0.0',
        )

    def test_ignores_non_release_tags_and_rejects_non_numeric_versions(self):
        for tag in ('dev1.2.3', 'adc-pre1.2.3', 'v1.2.3-rc1', 'v1.2'):
            self.assertIsNone(normalize_release_tag(tag))
        with self.assertRaises(ValueError):
            normalize_app_version('1.2.3-rc1')

    def test_cli_returns_normalized_version_or_empty_on_overflow(self):
        script = Path(__file__).resolve().with_name('app_version.py')
        cases = [
            (['--tag', 'v01.2.3'], '1.2.3', False),
            (['--tag', 'pre1.02.003'], '1.2.3', False),
            (['--tag', 'v18446744073709551616.0.0'], '', True),
            (['--tag', 'pre18446744073709551616.0.0'], '', True),
            (['--tag', 'dev18446744073709551616.0.0'], '', False),
            (['--tag', 'v1.2.3'], '1.2.3', False),
            (['--tag', 'pre1.2.3'], '1.2.3', False),
            (['01.02.000'], '1.2.0', False),
            (['18446744073709551616.0.0'], '', False),
        ]
        for args, expected, expect_warning in cases:
            proc = subprocess.run(
                [sys.executable, '-B', str(script), *args],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.stdout.strip(), expected, args)
            if expect_warning:
                self.assertIn('keeping default tauri.conf.json version', proc.stderr, args)
            else:
                self.assertEqual(proc.stderr.strip(), '', args)


class PackageRuntimeFromSource(unittest.TestCase):
    def test_builds_collector_and_static_resources_without_existing_app(self):
        macos_root = Path(__file__).resolve().parent
        with TemporaryDirectory(prefix='adc-pkg-test-') as tmp:
            root = Path(tmp)
            resources = root / 'MacOSRuntime'
            collector = root / 'MacOS/DamageCollector'
            env = {k: v for k, v in os.environ.items() if k not in {
                'DPS_EXISTING_RESOURCES',
                'ADC_OPERATORS_FILE',
            }}
            subprocess.run(
                [
                    sys.executable,
                    str(macos_root / 'package-runtime.py'),
                    str(macos_root),
                    str(resources),
                    '--collector-out',
                    str(collector),
                ],
                check=True,
                env=env,
            )
            self.assertTrue(collector.is_file())
            self.assertFalse((resources / 'Payload').exists())
            self.assertEqual(stat.S_IMODE(collector.stat().st_mode), 0o755)
            manifest = json.loads((resources / 'existing-runtime.json').read_text(encoding='utf-8'))
            self.assertEqual(manifest['collectorSHA256'], hashlib.sha256(collector.read_bytes()).hexdigest())
            self.assertEqual(manifest['clientVersion'], '2.8.01')
            self.assertNotIn('launcherSHA256', manifest)
            for name in ('existing-runtime.json', 'operator-names.json', 'operators.json', 'THIRD-PARTY-NOTICES.txt'):
                path = resources / name
                self.assertTrue(path.is_file(), f'missing {name}')
                self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o644)
            ent = subprocess.run(
                ['/usr/bin/codesign', '-d', '--entitlements', '-', '--xml', str(collector)],
                check=True,
                capture_output=True,
            )
            self.assertEqual(plistlib.loads(ent.stdout), {'com.apple.security.cs.debugger': True})

    def test_publish_supports_separate_macos_executable_directory(self):
        with TemporaryDirectory(prefix='adc-pub-macos-') as tmp:
            root = Path(tmp)
            staging = root / '.runtime.stage'
            candidate = staging / 'MacOS'
            candidate.mkdir(parents=True)
            binary = candidate / 'NativeBridge'
            binary.write_bytes(b'bridge-v1')
            binary.chmod(0o755)
            publish(staging, 'MacOS')
            published = root / 'MacOS/NativeBridge'
            self.assertEqual(published.read_bytes(), b'bridge-v1')
            self.assertTrue(os.access(published, os.X_OK))

    def test_transactional_publish_rolls_back_first_tree_when_second_fails(self):
        with TemporaryDirectory(prefix='adc-pub-rollback-') as tmp:
            root = Path(tmp)
            runtime = root / 'MacOSRuntime'
            macos = root / 'MacOS'
            runtime.mkdir()
            macos.mkdir()
            (runtime / 'existing-runtime.json').write_text('{"collectorSHA256":"v1"}\n', encoding='utf-8')
            (macos / 'DamageCollector').write_bytes(b'collector-v1')
            (macos / 'DamageCollector').chmod(0o755)

            staging = root / '.runtime.stage'
            cand_runtime = staging / 'MacOSRuntime'
            cand_macos = staging / 'MacOS'
            cand_runtime.mkdir(parents=True)
            cand_macos.mkdir(parents=True)
            (cand_runtime / 'existing-runtime.json').write_text('{"collectorSHA256":"v2"}\n', encoding='utf-8')
            (cand_macos / 'DamageCollector').write_bytes(b'collector-v2')
            (cand_macos / 'DamageCollector').chmod(0o755)

            # Force the second tree's backup rename to fail after the first tree has been published.
            blocker = staging / 'previous-MacOS'
            blocker.mkdir()
            (blocker / 'keep').touch()

            with self.assertRaises(OSError):
                publish(staging, 'MacOSRuntime', 'MacOS')

            self.assertEqual((runtime / 'existing-runtime.json').read_text(encoding='utf-8'),
                             '{"collectorSHA256":"v1"}\n')
            self.assertEqual((macos / 'DamageCollector').read_bytes(), b'collector-v1')

    def test_transactional_publish_preflights_missing_second_tree(self):
        with TemporaryDirectory(prefix='adc-pub-missing-') as tmp:
            root = Path(tmp)
            runtime = root / 'MacOSRuntime'
            runtime.mkdir()
            manifest = runtime / 'existing-runtime.json'
            manifest.write_text('{"collectorSHA256":"v1"}\n', encoding='utf-8')
            os.utime(runtime, (100, 100))

            staging = root / '.runtime.stage'
            cand_runtime = staging / 'MacOSRuntime'
            cand_runtime.mkdir(parents=True)
            (cand_runtime / 'existing-runtime.json').write_text('{"collectorSHA256":"v2"}\n', encoding='utf-8')

            with self.assertRaises(FileNotFoundError):
                publish(staging, 'MacOSRuntime', 'MacOS')

            self.assertEqual(manifest.read_text(encoding='utf-8'), '{"collectorSHA256":"v1"}\n')
            self.assertEqual(runtime.stat().st_mtime, 100)


if __name__ == '__main__':
    unittest.main()
