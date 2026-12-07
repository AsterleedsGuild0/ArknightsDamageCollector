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
    start: 'Start',
    stop: 'Stop',
  },
  settings: {
    overlayTab: 'Overlay',
    captureTab: 'Capture',
    scale: 'Panel scale',
    scaleHint: 'Multiplier on top of the size derived from the game height',
    horizontal: 'Horizontal position',
    vertical: 'Vertical position',
    positionHint: 'Panel top-left corner as a share of the game window',
    captureDir: 'Capture directory',
    captureDirPlaceholder: 'Collector default',
    captureDirHint:
      'An absolute path; leave empty for the collector default. Under Proton, Linux paths are passed as Z: paths.',
    allowUac: 'Allow one UAC prompt when Windows denies read access',
    revert: 'Revert',
    save: 'Save',
    saved: 'Settings saved',
  },
  errors: {
    configDir: 'Cannot locate the config directory: {detail}',
    readSettings: 'Cannot read {path}: {detail}',
    writeSettings: 'Cannot write {path}: {detail}',
    scaleRange: 'Scale must be between 0.25 and 4.',
    anchorRange: 'Panel position must be between 0 and 1.',
    relativeCaptureDir: 'The capture directory must be an absolute path.',
    alreadyRunning: 'The overlay is already running.',
    overlayMissing: 'Cannot start the overlay: {path} was not found.',
    gameNotRunning: 'Cannot start the overlay: Arknights.exe is not running. Start the game first.',
    multipleGames: 'Cannot start the overlay: multiple game clients are running.',
    gameEnvironment: 'Cannot start the overlay: the game process has no {variable}.',
    startOverlay: 'Cannot start the overlay: {detail}',
    stopOverlay: 'Cannot stop the overlay: {detail}',
    stopTimedOut: 'The overlay or the collector did not exit.',
    overlayStatus: 'Cannot read the overlay status: {detail}',
  } satisfies Record<CommandError['kind'], string>,
};

export type Messages = typeof en;
export default en;
