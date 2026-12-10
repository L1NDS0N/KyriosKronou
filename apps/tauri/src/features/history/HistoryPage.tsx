import { ClipboardList, RefreshCw } from 'lucide-react';
import { api } from '../../api/client';
import { Button, Callout, Card } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { useRunFinished } from '../tasks/useRunEvents';
import { HistoryTable } from './HistoryTable';

export function HistoryPage() {
  const { t } = useI18n();
  const history = useAsync(() => api.history.list({ limit: 500 }));
  useRunFinished(history.reload);
  return (
    <Card title={t('nav.history')} icon={ClipboardList} flush actions={<Button size="sm" icon={RefreshCw} onClick={history.reload}>{t('common.refresh')}</Button>}>
      {history.error ? <Callout tone="red">{errorText(t, history.error)}</Callout> : <HistoryTable rows={history.data ?? []} />}
    </Card>
  );
}
