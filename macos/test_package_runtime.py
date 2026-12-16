import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import signal
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest import mock

from app_version import normalize_app_version, normalize_release_tag
from publish_runtime import INCOMPLETE_MARKER, publish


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

    def _setup_two_generations(self, root: Path):
        runtime = root / 'MacOSRuntime'
        macos = root / 'MacOS'
        runtime.mkdir()
        macos.mkdir()
        (runtime / 'existing-runtime.json').write_text('{"collectorSHA256":"genA"}\n', encoding='utf-8')
        (macos / 'DamageCollector').write_bytes(b'collector-genA')
        (macos / 'DamageCollector').chmod(0o755)

        staging = root / '.runtime.stage'
        cand_runtime = staging / 'MacOSRuntime'
        cand_macos = staging / 'MacOS'
        cand_runtime.mkdir(parents=True)
        cand_macos.mkdir(parents=True)
        (cand_runtime / 'existing-runtime.json').write_text('{"collectorSHA256":"genB"}\n', encoding='utf-8')
        (cand_macos / 'DamageCollector').write_bytes(b'collector-genB')
        (cand_macos / 'DamageCollector').chmod(0o755)
        return runtime, macos, staging

    def _run_prepare_cleanup(self, build_dir: Path, staging_dir: Path) -> subprocess.CompletedProcess:
        prepare = Path(__file__).resolve().with_name('prepare-tauri.sh').read_text(encoding='utf-8')
        start = prepare.index('cleanup() {')
        end = prepare.index('\ntrap cleanup EXIT', start)
        cleanup_fn = prepare[start:end]
        script = f'set -euo pipefail\nBUILD="$1"\nSTAGING="$2"\n{cleanup_fn}\ncleanup\n'
        return subprocess.run(
            ['/bin/bash', '-c', script, '_', str(build_dir), str(staging_dir)],
            check=True,
            capture_output=True,
            text=True,
        )

    def test_interrupt_before_moving_second_tree_rolls_back_to_same_generation(self):
        with TemporaryDirectory(prefix='adc-pub-int3-') as tmp:
            root = Path(tmp)
            runtime, macos, staging = self._setup_two_generations(root)
            real_rename = Path.rename
            calls = {'n': 0}

            def interrupting_rename(self_path, target):
                calls['n'] += 1
                if calls['n'] == 3:
                    raise KeyboardInterrupt('simulated Ctrl+C before 3rd rename')
                return real_rename(self_path, target)

            with mock.patch.object(Path, 'rename', interrupting_rename):
                with self.assertRaises(KeyboardInterrupt):
                    publish(staging, 'MacOSRuntime', 'MacOS')

            self.assertFalse((staging / INCOMPLETE_MARKER).exists())
            self._run_prepare_cleanup(root, staging)
            self.assertFalse(staging.exists())
            self.assertEqual((runtime / 'existing-runtime.json').read_text(encoding='utf-8'),
                             '{"collectorSHA256":"genA"}\n')
            self.assertEqual((macos / 'DamageCollector').read_bytes(), b'collector-genA')

    def test_interrupt_after_moving_second_tree_backup_rolls_back_to_same_generation(self):
        with TemporaryDirectory(prefix='adc-pub-int4-') as tmp:
            root = Path(tmp)
            runtime, macos, staging = self._setup_two_generations(root)
            real_rename = Path.rename
            calls = {'n': 0}

            def interrupting_rename(self_path, target):
                calls['n'] += 1
                if calls['n'] == 4:
                    raise KeyboardInterrupt('simulated Ctrl+C before 4th rename')
                return real_rename(self_path, target)

            with mock.patch.object(Path, 'rename', interrupting_rename):
                with self.assertRaises(KeyboardInterrupt):
                    publish(staging, 'MacOSRuntime', 'MacOS')

            self.assertFalse((staging / INCOMPLETE_MARKER).exists())
            self._run_prepare_cleanup(root, staging)
            self.assertFalse(staging.exists())
            self.assertEqual((runtime / 'existing-runtime.json').read_text(encoding='utf-8'),
                             '{"collectorSHA256":"genA"}\n')
            self.assertEqual((macos / 'DamageCollector').read_bytes(), b'collector-genA')

    def test_failed_rollback_retains_backup_and_blocks_exit_cleanup(self):
        with TemporaryDirectory(prefix='adc-pub-rberr-') as tmp:
            root = Path(tmp)
            runtime, macos, staging = self._setup_two_generations(root)
            real_rename = Path.rename
            calls = {'n': 0}

            def failing_rename(self_path, target):
                calls['n'] += 1
                # Fail on 3rd rename (moving old MacOS) AND on 4th rename (first rollback rename).
                if calls['n'] in (3, 4):
                    raise OSError(f'injected rename failure #{calls["n"]}')
                return real_rename(self_path, target)

            stderr = io.StringIO()
            with mock.patch.object(Path, 'rename', failing_rename), mock.patch.object(sys, 'stderr', stderr):
                with self.assertRaises(OSError):
                    publish(staging, 'MacOSRuntime', 'MacOS')

            self.assertIn('Rollback incomplete; backups retained at', stderr.getvalue())
            self.assertTrue((staging / INCOMPLETE_MARKER).exists())
            self.assertTrue((staging / 'previous/existing-runtime.json').is_file())
            self.assertEqual(
                (staging / 'previous/existing-runtime.json').read_text(encoding='utf-8'),
                '{"collectorSHA256":"genA"}\n',
            )
            # Both live directories still exist (B manifest + A helper), yet EXIT cleanup MUST keep staging.
            self.assertTrue(runtime.is_dir() and macos.is_dir())
            cleanup_res = self._run_prepare_cleanup(root, staging)
            self.assertIn('Previous runtime backup retained at', cleanup_res.stderr)
            self.assertTrue(staging.exists())
            self.assertEqual(
                (staging / 'previous/existing-runtime.json').read_text(encoding='utf-8'),
                '{"collectorSHA256":"genA"}\n',
            )

    def test_deferred_sigint_during_publish_commits_same_generation_then_raises(self):
        with TemporaryDirectory(prefix='adc-pub-sigint-') as tmp:
            root = Path(tmp)
            runtime, macos, staging = self._setup_two_generations(root)
            real_rename = Path.rename
            calls = {'n': 0}

            def signaling_rename(self_path, target):
                calls['n'] += 1
                result = real_rename(self_path, target)
                if calls['n'] == 2:
                    os.kill(os.getpid(), signal.SIGINT)
                return result

            with mock.patch.object(Path, 'rename', signaling_rename):
                with self.assertRaises(KeyboardInterrupt):
                    publish(staging, 'MacOSRuntime', 'MacOS')

            self.assertFalse((staging / INCOMPLETE_MARKER).exists())
            self._run_prepare_cleanup(root, staging)
            self.assertFalse(staging.exists())
            self.assertEqual((runtime / 'existing-runtime.json').read_text(encoding='utf-8'),
                             '{"collectorSHA256":"genB"}\n')
            self.assertEqual((macos / 'DamageCollector').read_bytes(), b'collector-genB')


if __name__ == '__main__':
    unittest.main()
