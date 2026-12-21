import { ArrowUpCircle, Download, RefreshCw } from 'lucide-react';
import { api } from '../../api/client';
import { Badge, Button, Callout, Card } from '../../components/ui';
import { useUpdate } from '../../hooks/useUpdate';
import { useI18n } from '../../i18n';
import { errorText, maybeKey } from '../../lib/format';

export function UpdateCard() {
  const { t } = useI18n();
  const [s, setS] = useUpdate();
  const busy = s?.status === 'checking' || s?.status === 'downloading';
  const run = async (fn: () => Promise<typeof s>) => {
    try { setS(await fn()); } catch (e) { if (s) setS({ ...s, status: 'error', reason: errorText(t, e) }); }
  };
  const install = () => {
    if (window.confirm(t('update.confirmInstall', { v: s?.version ?? '' }))) void run(() => api.update.install());
  };

  return (
    <Card title={t('update.title')} icon={ArrowUpCircle}>
      {s && (
        <div className="list-item-meta">
          <span>{t('update.current', { v: s.current })}</span>
          {s.status !== 'idle' && <Badge tone={s.status === 'error' ? 'red' : s.status === 'available' || s.status === 'ready' ? 'green' : undefined}>{t(`update.status.${s.status as Exclude<typeof s.status, 'idle'>}`, { v: s.version, percent: s.percent })}</Badge>}
        </div>
      )}
      {s?.reason && <Callout tone={s.status === 'error' ? 'red' : undefined}>{maybeKey(t, s.reason)}</Callout>}
      {s?.status === 'available' && s.notes && <p className="update-notes">{s.notes}</p>}
      <div className="toolbar-group">
        <Button icon={RefreshCw} disabled={busy} onClick={() => void run(() => api.update.check())}>{t('update.check')}</Button>
        {s?.status === 'available' && <Button variant="primary" icon={Download} disabled={busy} onClick={install}>{t('update.install', { v: s.version })}</Button>}
      </div>
    </Card>
  );
}
