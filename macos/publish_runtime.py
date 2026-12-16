"""Publish verified runtime trees atomically without touching Cargo inputs on identical builds."""

import filecmp
import os
from pathlib import Path
import stat
import sys


def identical(candidate, current):
    mode = candidate.lstat().st_mode
    if mode != current.lstat().st_mode:
        return False
    if stat.S_ISREG(mode):
        return filecmp.cmp(candidate, current, shallow=False)
    if not stat.S_ISDIR(mode):
        return False
    names = set(os.listdir(candidate))
    return names == set(os.listdir(current)) and all(
        identical(candidate / name, current / name) for name in names
    )


def backup_name(name):
    return 'previous' if name == 'MacOSRuntime' else f'previous-{name}'


def rollback(staging, committed):
    for name, current, previous in reversed(committed):
        if os.path.lexists(current):
            current.rename(staging / name)
        if previous is not None and os.path.lexists(previous):
            previous.rename(current)


def publish(staging, *names):
    targets = names or ('MacOSRuntime',)
    planned = []
    for name in targets:
        candidate = staging / name
        if not os.path.lexists(candidate):
            raise FileNotFoundError(candidate)
        current = staging.parent / name
        if os.path.lexists(current) and identical(candidate, current):
            print(f'[package] {name} unchanged; kept timestamps')
            continue
        planned.append((name, candidate, current))

    committed = []
    for name, candidate, current in planned:
        previous = None
        try:
            if os.path.lexists(current):
                previous = staging / backup_name(name)
                current.rename(previous)
            candidate.rename(current)
        except OSError:
            if previous is not None and os.path.lexists(previous) and not os.path.lexists(current):
                previous.rename(current)
            rollback(staging, committed)
            raise
        committed.append((name, current, previous))

    for name, _, _ in committed:
        print(f'[package] {name} published')


if __name__ == '__main__':
    publish(Path(sys.argv[1]), *sys.argv[2:])
