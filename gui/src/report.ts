import type { OverlayExit } from './api';
import { i18n } from './i18n';

const ISSUES = 'https://github.com/AsterleedsGuild0/ArknightsDamageCollector/issues';

/** `text` as Markdown inline code, which keeps backslashes and spaces as they are. */
function code(text: string) {
  const longest = Math.max(0, ...Array.from(text.matchAll(/`+/g), (run) => run[0].length));
  const fence = '`'.repeat(longest + 1);
  return longest === 0 ? `${fence}${text}${fence}` : `${fence} ${text} ${fence}`;
}

export function exitDiagnostic(exit: OverlayExit) {
  // The live feed may already belong to another process when the user copies this exit.
  const startupErrors: Record<number, string> = {
    74: 'appLockAccess',
    75: 'appBusy',
    78: 'invalidDefaults',
  };
  return exit.os === 'macos' && exit.code != null ? startupErrors[exit.code] : undefined;
}

/**
 * What "Copy troubleshooting info" puts on the clipboard, in the current language: the facts of
 * the overlay's exit, with the program and each argument listed as data rather than as a command
 * to run, and the request for a local agent, which investigates read-only and, when the cause
 * stays unclear, drafts an issue without personal paths.
 */
export function reportText(exit: OverlayExit): string {
  const { t } = i18n.global;
  const mac = exit.os === 'macos';
  const key = exitDiagnostic(exit);
  const message = [key ? t('live.diagnostics.' + key) : null, exit.message]
    .filter(Boolean)
    .join(' ');
  return [
    `# ${t('report.title')}`,
    '',
    t(mac ? 'report.askMacos' : 'report.ask'),
    '',
    `## ${t('report.facts')}`,
    '',
    `- ${t('report.version', { version: exit.version })}`,
    `- ${exit.os === 'windows' ? t('report.windows') : exit.os === 'macos' ? t('live.reportMacos') : t('report.linux')}`,
    `- ${t(mac ? 'report.launchMacos' : 'report.launch')}`,
    `- ${t(mac ? 'report.collectorMacos' : 'report.collector', { path: code(exit.collector) })}`,
    `- ${t('report.code', { code: exit.code ?? t('report.unknown') })}`,
    `- ${t('report.message', { message: message || t('report.noMessage') })}`,
    `- ${t('report.program', { program: code(exit.program) })}`,
    `- ${t('report.args')}`,
    ...exit.args.map((arg, index) => `  ${index + 1}. ${code(arg)}`),
    '',
    `## ${t('report.next')}`,
    '',
    `- ${t(mac ? 'report.checkMacos' : 'report.check')}`,
    `- ${t('report.found')}`,
    `- ${t(mac ? 'report.issueMacos' : 'report.issue', { url: ISSUES })}`,
    '',
  ].join('\n');
}
