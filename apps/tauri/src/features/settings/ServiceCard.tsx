import { useState } from 'react';
import { Download, Play, Server, Square, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import type { ServiceAction, ServiceState } from '../../api/types';
import { Badge, Button, Callout, Card, type Tone } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

const TONE: Partial<Record<ServiceState, Tone>> = { running: 'green', stopped: 'red', startPending: 'amber', stopPending: 'amber' };

export function ServiceCard() {
  const { t } = useI18n();
  const status = useAsync(() => api.service.status());
  const [busy, setBusy] = useState<ServiceAction | null>(null);
  const [error, setError] = useState<string | null>(null);
  const s = status.data;

  const run = async (action: ServiceAction) => {
    setBusy(action);
    setError(null);
    try { await api.service.control(action); } catch (e) { setError(errorText(t, e)); }
    finally { setBusy(null); void status.reload(); }
  };

  const installed = s && s.state !== 'notInstalled' && s.state !== 'unsupported';
  const button = (action: ServiceAction, icon: typeof Play, variant?: 'primary' | 'danger') => (
    <Button size="sm" variant={variant} icon={icon} disabled={busy !== null} onClick={() => run(action)}>{t(`service.${action}`)}</Button>
  );

  return (
    <Card title={t('service.title')} icon={Server}>
      <Callout>{t('service.intro')}</Callout>
      {error && <Callout tone="red">{error}</Callout>}
      <div className="list-item-meta" style={{ marginBottom: 16 }}>
        <span>{t('service.state')}: {s && <Badge tone={TONE[s.state]}>{t(`service.states.${s.state}`)}</Badge>}</span>
        <span>{t('service.name')}: {s?.name}</span>
        {s?.pid ? <span>{t('service.pid')}: {s.pid}</span> : null}
      </div>
      {s?.state !== 'unsupported' && (
        <div className="toolbar-group">
          {!installed && button('install', Download, 'primary')}
          {installed && s?.state !== 'running' && button('start', Play, 'primary')}
          {installed && s?.state === 'running' && button('stop', Square)}
          {installed && button('uninstall', Trash2, 'danger')}
          <span className="field-hint" style={{ margin: 0 }}>{t('service.uacHint')}</span>
        </div>
      )}
    </Card>
  );
}
