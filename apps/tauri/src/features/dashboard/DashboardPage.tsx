import { CircleCheck, CircleX, Clock3, History, Play, RefreshCw } from 'lucide-react';
import { api } from '../../api/client';
import { Button, Card, StatCard, StatsGrid } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { HistoryTable } from '../history/HistoryTable';
import { useRunFinished } from '../tasks/useRunEvents';
import { LegacyNotice } from './LegacyNotice';

export function DashboardPage() {
  const { t } = useI18n();
  const stats = useAsync(() => api.dashboard.stats());
  const recent = useAsync(() => api.history.list({ limit: 8 }));
  const reload = () => { void stats.reload(); void recent.reload(); };
  useRunFinished(reload);
  const s = stats.data;
  return (
    <>
      <StatsGrid>
        <StatCard label={t('dashboard.totalTasks')} value={s?.totalTasks ?? '–'} icon={Clock3} />
        <StatCard label={t('dashboard.active')} value={s?.activeTasks ?? '–'} icon={Play} tone="green" />
        <StatCard label={t('dashboard.successToday')} value={s?.successToday ?? '–'} icon={CircleCheck} tone="amber" />
        <StatCard label={t('dashboard.errorsToday')} value={s?.errorsToday ?? '–'} icon={CircleX} tone="red" />
      </StatsGrid>
      <LegacyNotice />
      <Card title={t('dashboard.recentHistory')} icon={History} flush actions={<Button size="sm" icon={RefreshCw} onClick={reload}>{t('common.refresh')}</Button>}>
        <HistoryTable rows={recent.data ?? []} />
      </Card>
    </>
  );
}
