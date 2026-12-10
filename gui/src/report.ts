import type { OverlayReport } from './api';
import { i18n } from './i18n';

const ISSUES = 'https://github.com/AsterleedsGuild0/ArknightsDamageCollector/issues';

/** An argument as a shell would need it, so the command line reads back unambiguously. */
function quote(arg: string) {
  return /[\s"]/.test(arg) ? `"${arg.replaceAll('"', '\\"')}"` : arg;
}

/**
 * What "Copy troubleshooting info" puts on the clipboard, in the current language: the facts of
 * the overlay's last start and the request for a local agent, which investigates read-only and,
 * when the cause stays unclear, drafts an issue without personal paths.
 */
export function reportText(report: OverlayReport): string {
  const { t } = i18n.global;
  const unknown = t('report.unknown');
  return [
    `# ${t('report.title')}`,
    '',
    t('report.ask'),
    '',
    `## ${t('report.facts')}`,
    '',
    `- ${t('report.version', { version: report.version })}`,
    `- ${report.os === 'windows' ? t('report.windows') : t('report.linux')}`,
    `- ${t('report.launch')}`,
    `- ${t('report.collector', { path: report.collector })}`,
    `- ${t('report.code', { code: report.code ?? unknown })}`,
    `- ${t('report.message', { message: report.message ?? unknown })}`,
    '',
    t('report.commandLine'),
    '',
    '```',
    report.commandLine.map(quote).join(' '),
    '```',
    '',
    `## ${t('report.next')}`,
    '',
    `- ${t('report.check')}`,
    `- ${t('report.found')}`,
    `- ${t('report.issue', { url: ISSUES })}`,
    '',
  ].join('\n');
}
