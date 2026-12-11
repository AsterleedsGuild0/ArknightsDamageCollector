import type { CommandError } from '../api';

/** English, the fallback language; every other locale has the same keys. */
const en = {
  app: {
    title: 'Arknights Damage',
    subtitle: 'Garrison protocol',
    language: 'Language',
  },
  language: {
    system: 'Follow system',
  },
  pages: {
    control: 'Overlay',
    settings: 'Settings',
  },
  status: {
    running: 'Running',
    stopped: 'Stopped',
    exited: 'Exited',
    exitedWithCode: 'Exited ({code})',
  },
  control: {
    title: 'Damage overlay',
    subtitle: 'Status: {status}',
    description:
      'Starts the overlay with the saved settings. The overlay runs the collector and draws per-operator damage over the game window; stopping it also stops the collector.',
    unsaved: 'Settings have unsaved changes; the overlay uses the saved settings.',
    exited: 'The overlay exited: {message}',
    exitedSilently: 'The overlay exited without an error message.',
    start: 'Start',
    stop: 'Stop',
  },
  settings: {
    overlayTab: 'Overlay',
    captureTab: 'Capture',
    operatorsTab: 'Operator names',
    scale: 'Panel scale',
    scaleHint: 'Multiplier on top of the size derived from the game height',
    horizontal: 'Horizontal position',
    vertical: 'Vertical position',
    positionHint: 'Panel top-left corner as a share of the game window',
    keep: "Keep the last battle's damage",
    keepHint:
      'Counted from the end of a battle. At 0 it stays until the next battle starts; a new battle always clears it.',
    keepUntilNext: 'Until the next battle',
    keepSeconds: '{seconds} s',
    captureDir: 'Capture directory',
    captureDirPlaceholder: 'Collector default',
    captureDirHint:
      'An absolute path; leave empty for the collector default. Under Proton, Linux paths are passed as Z: paths.',
    revert: 'Revert',
    save: 'Save',
    saved: 'Settings saved',
  },
  operators: {
    downloaded: 'Downloaded table: {count} operators, last changed {time}.',
    bundled: 'Table bundled with the program: {count} operators.',
    none: 'No name table: operators show their codenames, such as ghost.',
    update: 'Update now',
    updated: 'Updated from {source}.',
    restart: ' Restart the overlay to show the new names.',
    upToDate: 'Already up to date ({source}).',
    failed: 'No source could update the names:',
    failure: '{source}: {detail}',
    auto: 'Update when the GUI starts',
    url: 'Custom source URL',
    urlHint:
      "An HTTPS copy of MAA's battle_data.json, tried after GitHub and jsDelivr. Applies once saved.",
    skipped:
      'Ignored the damaged name table {path}: {detail}. The overlay uses the next usable table, or codenames.',
  },
  report: {
    copy: 'Copy troubleshooting info',
    contents:
      "The report holds full paths, the overlay's arguments and the error as shown. With clipboard sync on, copied text can reach your other devices.",
    copied: 'Copied. Paste it to a local AI agent to investigate.',
    title: 'Arknights damage overlay: troubleshooting',
    ask: 'Please find out why the overlay below exited. Only read: do not elevate privileges, change the integrity labels of files or folders, turn off a sandbox, or change the programs. Before running anything that changes the system, tell me why and what you would run, and let me decide.',
    facts: 'This start',
    version: 'Program version: {version}',
    windows: 'System: Windows',
    linux: "System: Linux, with the overlay and the collector in the game's Proton (Wine) session",
    launch:
      'Started from the GUI with Start. The overlay is responsible for starting the collector.',
    collector: 'Expected collector path, next to the overlay: {path}',
    code: 'Exit code: {code}',
    unknown: 'unknown',
    message: 'Error as shown: {message}',
    noMessage: 'none captured',
    program: 'Program the GUI started: {program}',
    args: 'Its arguments, in order (diagnostic data, not a command to run):',
    next: 'What to do',
    check:
      "Check the collector's program file, its folder, and the environment that started it, such as the integrity label icacls lists and the process that started the GUI. Mark what you cannot confirm as uncertain.",
    found: 'If you find the cause, show the evidence and the steps to fix it.',
    issue:
      'If the evidence points to another cause, or the cause stays unclear, draft an issue for {url}: the Windows and program versions, how the programs were started, the error as shown, and what you confirmed about the program file, its folder and the starting environment, marking anything uncertain. Remove user names and personal folders from paths, and attach no capture files (*.jsonl).',
  },
  errors: {
    configDir: 'Cannot locate the config directory: {detail}',
    readSettings: 'Cannot read {path}: {detail}',
    writeSettings: 'Cannot write {path}: {detail}',
    scaleRange: 'Scale must be between 0.25 and 4.',
    anchorRange: 'Panel position must be between 0 and 1.',
    keepRange: "The time a battle's damage stays must be between 0 and 600 seconds.",
    relativeCaptureDir: 'The capture directory must be an absolute path.',
    operatorsUrl: 'The custom source URL must start with https://.',
    alreadyRunning: 'The overlay is already running.',
    overlayMissing: 'Cannot start the overlay: {path} was not found.',
    gameNotRunning: 'Cannot start the overlay: Arknights.exe is not running. Start the game first.',
    multipleGames: 'Cannot start the overlay: multiple game clients are running.',
    gameEnvironment: 'Cannot start the overlay: the game process has no {variable}.',
    startOverlay: 'Cannot start the overlay: {detail}',
    stopOverlay: 'Cannot stop the overlay: {detail}',
    stopTimedOut: 'The overlay or the collector did not exit.',
    overlayStatus: 'Cannot read the overlay status: {detail}',
    overlayLanguage: 'Cannot switch the overlay language: {detail}',
    clipboard: 'Cannot copy to the clipboard: {detail}',
    dataDir: 'Cannot locate the data directory: {detail}',
    readOperators: 'Cannot read {path}: {detail}',
    writeOperators: 'Cannot write {path}: {detail}',
    invalidOperators: 'Not an operator name table: {detail}',
    noOperators: 'The operator name table names no operators.',
  } satisfies Record<CommandError['kind'], string>,
};

export type Messages = typeof en;
export default en;
