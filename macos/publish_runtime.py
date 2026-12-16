"""Publish verified runtime trees atomically without touching Cargo inputs on identical builds."""

import filecmp
import os
from pathlib import Path
import signal
import stat
import sys
import threading

INCOMPLETE_MARKER = '.publish-incomplete'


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
    errors = []
    for name, current, previous in reversed(committed):
        try:
            if os.path.lexists(current):
                candidate = staging / name
                if os.path.lexists(candidate):
                    candidate = staging / f'rolled-back-{name}'
                current.rename(candidate)
            if previous is not None and os.path.lexists(previous):
                previous.rename(current)
        except BaseException as err:
            errors.append((name, err))
    return errors


def _install_signal_deferral():
    if threading.current_thread() is not threading.main_thread():
        return [], lambda: None
    deferred = []
    saved = []

    def defer(signum, _frame):
        if not deferred:
            deferred.append(signum)

    for sig_name in ('SIGINT', 'SIGTERM'):
        sig = getattr(signal, sig_name, None)
        if sig is None:
            continue
        prev = signal.getsignal(sig)
        if prev is signal.SIG_IGN:
            continue
        signal.signal(sig, defer)
        saved.append((sig, prev))

    def restore():
        for sig, prev in saved:
            signal.signal(sig, prev)

    return deferred, restore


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

    if not planned:
        return

    marker = staging / INCOMPLETE_MARKER
    marker.write_text('\n'.join(name for name, _, _ in planned) + '\n', encoding='utf-8')

    committed = []
    deferred_signals, restore_signals = _install_signal_deferral()
    try:
        for name, candidate, current in planned:
            previous = None
            backed_up = False
            try:
                if os.path.lexists(current):
                    previous = staging / backup_name(name)
                    current.rename(previous)
                    backed_up = True
                candidate.rename(current)
            except BaseException:
                rollback_errors = []
                if backed_up:
                    try:
                        if os.path.lexists(previous) and not os.path.lexists(current):
                            previous.rename(current)
                    except BaseException as err:
                        rollback_errors.append((name, err))
                rollback_errors.extend(rollback(staging, committed))
                if rollback_errors:
                    print(
                        f'[package] Rollback incomplete; backups retained at {staging}',
                        file=sys.stderr,
                    )
                else:
                    try:
                        marker.unlink()
                    except FileNotFoundError:
                        pass
                raise
            committed.append((name, current, previous))

        try:
            marker.unlink()
        except FileNotFoundError:
            pass
    finally:
        restore_signals()

    for name, _, _ in committed:
        print(f'[package] {name} published')

    if deferred_signals:
        signal.raise_signal(deferred_signals[0])


if __name__ == '__main__':
    publish(Path(sys.argv[1]), *sys.argv[2:])
