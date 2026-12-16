"""Normalize three-part numeric release versions for Tauri SemVer configuration."""
from __future__ import annotations

import re
import sys

U64_MAX = (1 << 64) - 1
TAG_RE = re.compile(r'^(?:v|pre)([0-9]+\.[0-9]+\.[0-9]+)$')
VERSION_RE = re.compile(r'^([0-9]+)\.([0-9]+)\.([0-9]+)$')


def normalize_app_version(raw: str) -> str | None:
    """Return a SemVer-safe X.Y.Z string, or None if any component exceeds u64::MAX.

    Raises ValueError if `raw` is not three dot-separated ASCII digit components.
    Leading zeros are stripped per component while keeping a single '0' for all-zero segments.
    """
    match = VERSION_RE.fullmatch(raw)
    if not match:
        raise ValueError(f'expected numeric X.Y.Z version, got: {raw!r}')
    parts: list[str] = []
    for segment in match.groups():
        normalized = segment.lstrip('0') or '0'
        if int(normalized) > U64_MAX:
            return None
        parts.append(normalized)
    return '.'.join(parts)


def normalize_release_tag(tag: str) -> str | None:
    """Extract and normalize a vX.Y.Z or preX.Y.Z release tag for Tauri, else None."""
    match = TAG_RE.fullmatch(tag)
    if not match:
        return None
    return normalize_app_version(match.group(1))


def main(argv: list[str]) -> int:
    if len(argv) == 3 and argv[1] == '--tag':
        tag = argv[2]
        match = TAG_RE.fullmatch(tag)
        if not match:
            return 0
        result = normalize_app_version(match.group(1))
        if result is not None:
            print(result)
        else:
            print(
                f"app_version.py: warning: release tag '{tag}' exceeds SemVer u64 range; "
                'keeping default tauri.conf.json version',
                file=sys.stderr,
            )
        return 0
    if len(argv) == 2:
        try:
            result = normalize_app_version(argv[1])
        except ValueError as err:
            print(f'app_version.py: {err}', file=sys.stderr)
            return 2
        if result is not None:
            print(result)
        return 0
    print('usage: app_version.py [--tag <tag> | <X.Y.Z>]', file=sys.stderr)
    return 2


if __name__ == '__main__':
    raise SystemExit(main(sys.argv))
