"""Stage the current reader and its static runtime data from source."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import plistlib
import shutil
import subprocess
import tempfile

CLIENT_IDENTIFIER = 'local.arknights.damageprobe.catalyst.20261207'
CLIENT_VERSION = '2.8.01'
METADATA_SHA256 = 'bb5be8ee6fe7ad3621b17cc5ef990da3c3551c13e7a83af2af6c5125c1dea486'
REQUIRED_ENTITLEMENTS = {'com.apple.security.cs.debugger': True}


def read_entitlements(path: pathlib.Path) -> dict:
    result = subprocess.run(
        ['/usr/bin/codesign', '-d', '--entitlements', '-', '--xml', str(path)],
        check=True,
        capture_output=True,
    )
    if not result.stdout.strip():
        return {}
    return plistlib.loads(result.stdout)


def sign_binary(path: pathlib.Path, entitlements_file: pathlib.Path) -> None:
    subprocess.run(
        [
            '/usr/bin/codesign',
            '--force',
            '--sign',
            '-',
            '--timestamp=none',
            '--entitlements',
            str(entitlements_file),
            str(path),
        ],
        check=True,
    )


def load_base_manifest(existing_resources: pathlib.Path | None) -> dict:
    manifest = {
        'clientIdentifier': CLIENT_IDENTIFIER,
        'clientVersion': CLIENT_VERSION,
        'metadataSHA256': METADATA_SHA256,
    }
    if existing_resources is None:
        return manifest
    existing = json.loads((existing_resources / 'existing-runtime.json').read_text())
    reader_candidates = [
        existing_resources / 'Payload/DamageCollector',
        existing_resources.parent.parent / 'MacOS/DamageCollector',
        existing_resources.parent / 'MacOS/DamageCollector',
    ]
    reader = next((candidate for candidate in reader_candidates if candidate.is_file()), None)
    if reader is None:
        raise SystemExit(f'Missing existing DamageCollector under {existing_resources}')
    if hashlib.sha256(reader.read_bytes()).hexdigest() != existing['collectorSHA256']:
        raise SystemExit('The existing collector no longer matches its manifest')
    subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(reader)], check=True)
    if read_entitlements(reader) != REQUIRED_ENTITLEMENTS:
        raise SystemExit('Unexpected existing reader entitlements; no permission changes were made')
    if existing.get('clientIdentifier') != CLIENT_IDENTIFIER:
        raise SystemExit('Unexpected existing clientIdentifier in manifest')
    if existing.get('clientVersion') != CLIENT_VERSION:
        raise SystemExit('Unexpected existing clientVersion in manifest')
    if existing.get('launcherSHA256'):
        manifest['launcherSHA256'] = existing['launcherSHA256']
    return manifest


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=pathlib.Path)
    parser.add_argument('output', type=pathlib.Path)
    parser.add_argument('--collector-out', type=pathlib.Path, default=None)
    args = parser.parse_args()

    source = args.source.resolve()
    output = args.output
    collector_out = args.collector_out or (output / 'Payload/DamageCollector')
    entitlements_file = source / 'entitlements/collector.plist'
    checked_entitlements = plistlib.loads(entitlements_file.read_bytes())
    if checked_entitlements != REQUIRED_ENTITLEMENTS:
        raise SystemExit('Checked-in collector entitlements must contain only com.apple.security.cs.debugger')

    existing_env = os.environ.get('DPS_EXISTING_RESOURCES', '').strip()
    manifest = load_base_manifest(pathlib.Path(existing_env) if existing_env else None)

    output.mkdir(parents=True, exist_ok=True)
    collector_out.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix='adc-metrics-reader-') as temporary:
        compiled = pathlib.Path(temporary) / 'DamageCollector'
        subprocess.run(
            [
                '/usr/bin/xcrun',
                'clang',
                '-target',
                'arm64-apple-macos13',
                '-O2',
                '-fobjc-arc',
                '-framework',
                'Foundation',
                str(source / 'Collector.m'),
                '-o',
                str(compiled),
            ],
            check=True,
        )
        sign_binary(compiled, entitlements_file)
        subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(compiled)], check=True)
        if read_entitlements(compiled) != REQUIRED_ENTITLEMENTS:
            raise SystemExit('Reader entitlements changed; refusing to package it')
        shutil.copy2(compiled, collector_out)
        collector_out.chmod(0o755)

    manifest['collectorSHA256'] = hashlib.sha256(collector_out.read_bytes()).hexdigest()
    manifest_path = output / 'existing-runtime.json'
    manifest_path.write_text(json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
    manifest_path.chmod(0o644)

    for name in ('operator-names.json', 'THIRD-PARTY-NOTICES.txt'):
        dest = output / name
        shutil.copyfile(source / name, dest)
        dest.chmod(0o644)

    operators_dest = output / 'operators.json'
    operators_override = os.environ.get('ADC_OPERATORS_FILE', '').strip()
    if operators_override:
        shutil.copyfile(operators_override, operators_dest)
    else:
        # MAA-compatible fallback for offline/local builds; downloaded tables take priority.
        names = json.loads((source / 'operator-names.json').read_text(encoding='utf-8'))
        operators_dest.write_text(
            json.dumps({'chars': {key: {'name': name} for key, name in names.items()}}, ensure_ascii=False),
            encoding='utf-8',
        )
    operators_dest.chmod(0o644)


if __name__ == '__main__':
    main()
