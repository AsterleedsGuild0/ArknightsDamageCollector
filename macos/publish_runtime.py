"""Publish the verified runtime without touching Cargo inputs on an identical build."""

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


def publish(staging):
    candidate = staging / 'MacOSRuntime'
    current = staging.parent / candidate.name
    if os.path.lexists(current):
        if identical(candidate, current):
            print('[package] MacOSRuntime unchanged; kept timestamps')
            return
        # Move the entire old tree aside, including files no longer generated.
        # The caller owns this temporary directory and removes it on exit.
        previous = staging / 'previous'
        current.rename(previous)
        try:
            candidate.rename(current)
        except OSError:
            previous.rename(current)
            raise
    else:
        candidate.rename(current)
    print('[package] MacOSRuntime published')


if __name__ == '__main__':
    publish(Path(sys.argv[1]))
