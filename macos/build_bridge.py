"""Reuse the published bridge only when its build inputs and signed bytes match."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def toolchain():
    compiler = subprocess.check_output(['/usr/bin/xcrun', '--find', 'swiftc'], text=True).strip()
    sdk = subprocess.check_output(['/usr/bin/xcrun', '--show-sdk-path'], text=True).strip()
    return [compiler, sdk, subprocess.check_output([compiler, '--version'], text=True),
            subprocess.check_output(['/usr/bin/xcrun', '--show-sdk-build-version'], text=True)]


def build_key(arguments, tools):
    inputs = [digest(Path(__file__)), arguments, tools,
              {key: os.environ.get(key) for key in ('DEVELOPER_DIR', 'TOOLCHAINS', 'SDKROOT',
                                                     'MACOSX_DEPLOYMENT_TARGET', 'SWIFTFLAGS')},
              [digest(Path(arg)) for arg in arguments if arg.endswith('.swift')]]
    return hashlib.sha256(json.dumps(inputs).encode()).hexdigest()


def restore(previous, stamp, key, output):
    if not stamp.is_file() or not previous.is_file() or previous.is_symlink():
        return False
    expected = stamp.read_bytes().split()
    if len(expected) != 2 or expected[0] != key.encode():
        return False
    shutil.copyfile(previous, output)
    if digest(output).encode() != expected[1]:
        output.unlink()
        return False
    output.chmod(0o755)
    return True


def build(output, arguments):
    staging = output.parents[1]
    previous = staging.parent / output.parent.name / output.name
    stamp = staging.parent / 'bridge.sha256'
    key = build_key(arguments, toolchain())
    if restore(previous, stamp, key, output):
        print('[package] Swift bridge cache hit')
        return

    print('[package] Swift bridge cache miss; compiling', flush=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(['/usr/bin/xcrun', 'swiftc', *arguments, '-o', output], check=True)
    start = time.monotonic()
    subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', '--timestamp=none', str(output)], check=True)
    output.chmod(0o755)
    print(f'[package] Bridge signing: {time.monotonic() - start:.3f} s')
    # The caller publishes this stamp only after verifying the complete runtime.
    (staging / stamp.name).write_text(f'{key} {digest(output)}\n')


if __name__ == '__main__':
    build(Path(sys.argv[1]), sys.argv[2:])
