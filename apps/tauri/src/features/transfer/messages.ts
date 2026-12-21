// Textos dos resultados de exportar/importar, compartilhados por Tarefas,
// Backups e Histórico.
import type { BackupImportReport, ExportDone, TaskImportReport } from '../../api/types';
import { isApiError } from '../../api/types';
import type { MessageKey } from '../../i18n';
import { errorText } from '../../lib/format';

type T = (key: MessageKey, vars?: Record<string, string | number>) => string;

const FILE_ERRORS = ['importFile', 'importEmpty', 'importVersion', 'importTooLarge', 'importItem'] as const;
type FileError = (typeof FILE_ERRORS)[number];
const isFileError = (m: string): m is FileError => (FILE_ERRORS as readonly string[]).includes(m);

/** O backend manda `error.validation` com o motivo do arquivo na mensagem. */
export function transferErrorText(t: T, e: unknown): string {
  if (isApiError(e) && e.code === 'error.validation' && isFileError(e.message)) return t(`transfer.errors.${e.message}`);
  return errorText(t, e);
}

export function exportedText(t: T, r: ExportDone): string {
  return t('transfer.exported', { n: r.count, path: r.path });
}

/** Linhas do resultado da importação de tarefas (tudo ou nada). */
export function taskImportLines(t: T, r: TaskImportReport): { ok: boolean; lines: string[] } {
  if (r.errors.length) {
    return {
      ok: false,
      lines: [
        t('transfer.rejected', { n: r.errors.length }),
        ...r.errors.map((e) => t('transfer.itemError', {
          index: e.index,
          name: e.name ? ` (${e.name})` : '',
          error: isFileError(e.message) ? t(`transfer.errors.${e.message}`) : errorText(t, e),
        })),
      ],
    };
  }
  const lines = [t('transfer.importedTasks', { n: r.imported.length })];
  if (r.nssm.length) lines.push(t('transfer.nssm', { names: r.nssm.join(', ') }));
  return { ok: true, lines };
}

export function backupImportText(t: T, r: BackupImportReport): string {
  return t('transfer.importedBackup', { name: r.name, targets: r.targets ? t('transfer.targetsNote', { n: r.targets }) : '' });
}
