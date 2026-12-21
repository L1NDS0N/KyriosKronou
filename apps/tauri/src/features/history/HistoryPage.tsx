import { useState } from 'react';
import { ClipboardList, Download, RefreshCw } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import { Button, Callout, Card } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { useRunFinished } from '../tasks/useRunEvents';
import { HistoryTable } from './HistoryTable';
import type { HistoryExportFormat } from '../../api/types';
import { exportedText, transferErrorText } from '../transfer/messages';

export function HistoryPage() {
  const { t } = useI18n();
  const history = useAsync(() => api.history.list({ limit: 500 }));
  useRunFinished(history.reload);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);
  const exportAs = async (format: HistoryExportFormat) => {
    setNotice(null);
    try {
      const r = await api.transfer.exportHistory(format);
      if (r) setNotice({ ok: true, text: exportedText(t, r) });
    } catch (e) { setNotice({ ok: false, text: transferErrorText(t, e) }); }
  };
  const actions = (
    <div className="toolbar-group">
      {!isWeb && <Button size="sm" icon={Download} onClick={() => void exportAs('csv')}>{t('transfer.exportCsv')}</Button>}
      {!isWeb && <Button size="sm" icon={Download} onClick={() => void exportAs('json')}>{t('transfer.exportJson')}</Button>}
      <Button size="sm" icon={RefreshCw} onClick={history.reload}>{t('common.refresh')}</Button>
    </div>
  );
  return (
    <Card title={t('nav.history')} icon={ClipboardList} flush actions={actions}>
      {notice && <Callout tone={notice.ok ? undefined : 'red'}>{notice.text}</Callout>}
      {history.error ? <Callout tone="red">{errorText(t, history.error)}</Callout> : <HistoryTable rows={history.data ?? []} />}
    </Card>
  );
}
