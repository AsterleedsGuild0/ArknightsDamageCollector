#!/usr/bin/env bash
# Run a Windows executable inside the running Arknights Proton session: same runner,
# same WINEPREFIX and sync mode as the game, hence the same wineserver.
# Relies on the game's container sharing the host PID namespace and /tmp.
# Usage: overlay/proton-run.sh 'Z:\path\to\program.exe' [args...]
set -euo pipefail
# Only this user's game, and only when exactly one runs: the session must not be ambiguous.
mapfile -t pids < <(pgrep -u "$(id -u)" -x Arknights.exe || true)
case ${#pids[@]} in
0) echo "Arknights.exe is not running" >&2; exit 1 ;;
1) pid=${pids[0]} ;;
*) echo "more than one Arknights.exe is running" >&2; exit 1 ;;
esac
env_of() { tr '\0' '\n' < "/proc/$pid/environ"; }
runner=$(env_of | awk -F= '$1=="STEAM_COMPAT_TOOL_PATHS"{print substr($0, index($0,"=")+1)}')
runner=${runner%%:*}
wine_bin=""
if [[ -n "$runner" && -x "$runner/files/bin/wine" ]]; then
  wine_bin="$runner/files/bin/wine"
else
  wine_loader=$(env_of | awk -F= '$1=="WINELOADER"{print substr($0, index($0,"=")+1); exit}')
  wine_env=$(env_of | awk -F= '$1=="WINE"{print substr($0, index($0,"=")+1); exit}')
  if [[ -n "$wine_loader" && -x "$wine_loader" ]]; then
    wine_bin="$wine_loader"
  elif [[ -n "$wine_env" && -x "$wine_env" ]]; then
    wine_bin="$wine_env"
  else
    exe_dir=$(dirname -- "$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)")
    for cand in "$exe_dir/wine" "$exe_dir/wine64" "$exe_dir/../bin/wine" "$exe_dir/../bin/wine64" /usr/bin/wine; do
      if [[ -x "$cand" ]]; then
        wine_bin="$cand"
        break
      fi
    done
  fi
fi
if [[ -z "$wine_bin" ]]; then
  echo "could not locate wine binary for Arknights.exe (pid $pid)" >&2
  exit 1
fi
mapfile -t vars < <(env_of | awk -F= '
  $1 ~ /^(WINE[A-Z_]*|DISPLAY|WAYLAND_DISPLAY|XDG_RUNTIME_DIR|HOME|LANG|LC_ALL)$/ &&
  $1 !~ /^(WINESERVERSOCKET|WINEPRELOADRESERVE|WINELOADERNOEXEC|WINEDEBUG)$/')
exec env -i "${vars[@]}" PATH=/usr/bin:/bin WINEDEBUG="${WINEDEBUG:--all}" "$wine_bin" "$@"
