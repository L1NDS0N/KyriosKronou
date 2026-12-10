import { History } from 'lucide-react';
import type { HistoryEntry } from '../../api/types';
import { DataTable, EmptyState, type Column } from '../../components/ui';
import { useI18n } from '../../i18n';
import { formatDateTime, formatDuration } from '../../lib/format';
import { StatusBadge } from './StatusBadge';

/** Usada no Painel (recentes) e na tela de Histórico (completa). */
export function HistoryTable({ rows }: { rows: HistoryEntry[] }) {
  const { t, lang } = useI18n();
  const columns: Column<HistoryEntry>[] = [
    { key: 'when', header: t('history.when'), width: '150px', render: (r) => <span className="mono">{formatDateTime(lang, r.startedAt)}</span> },
    { key: 'task', header: t('history.task'), render: (r) => r.taskName },
    { key: 'status', header: t('history.status'), width: '130px', render: (r) => <StatusBadge status={r.status} /> },
    { key: 'duration', header: t('history.duration'), width: '110px', render: (r) => <span className="mono">{formatDuration(r.durationMs)}</span> },
    { key: 'message', header: t('history.message'), render: (r) => <span className="muted">{r.message}</span> },
  ];
  return <DataTable columns={columns} rows={rows} rowKey={(r) => r.id} empty={<EmptyState icon={History} title={t('history.empty')} />} />;
}
