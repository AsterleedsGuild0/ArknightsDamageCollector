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

from publish_runtime import publish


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


if __name__ == '__main__':
    unittest.main()
