import { useCallback, useEffect, useState } from 'react';
import { Play, RefreshCw, ServerOff, ShieldAlert } from 'lucide-react';
import { App } from '../../App';
import { api } from '../../api/client';
import { SERVICE_EVENT } from '../../api/desktop';
import type { ApiError, ServiceAccount, ServiceState } from '../../api/types';
import { Button, Callout, Card } from '../../components/ui';
import { Background } from '../../components/layout/Background';
import { Titlebar } from '../../components/layout/Titlebar';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { setRunsAllowed } from '../runs/store';

const RETRY_MS = 3000;

/** Raiz da janela. No modo direto, o app como sempre foi. No modo serviço, só
 *  entra depois que o serviço atende e diz o que a conta pode; e avisa, sem
 *  derrubar o que está aberto, se ele parar no meio. */
export function DesktopRoot() {
  const [mode, setMode] = useState<'direct' | 'service' | undefined>();
  useEffect(() => { api.backend.mode().then(setMode, () => setMode('direct')); }, []);
  if (!mode) return null;
  return mode === 'direct' ? <App /> : <ServiceRoot />;
}

export function ServiceRoot() {
  const [account, setAccount] = useState<ServiceAccount | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const load = useCallback(async () => {
    try {
      const a = await api.backend.account();
      setRunsAllowed(a.scopes.includes('runs:view'));
      setAccount(a);
      setError(null);
    } catch (e) { setError(e as ApiError); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  // O aviso vem de qualquer pedido que falhe; a volta, da consulta abaixo.
  useEffect(() => {
    const on = (e: Event) => { if (!(e as CustomEvent<boolean>).detail) setError({ code: 'service.offline', message: '' }); };
    window.addEventListener(SERVICE_EVENT, on);
    return () => window.removeEventListener(SERVICE_EVENT, on);
  }, []);
  const offline = error?.code === 'service.offline';
  useEffect(() => {
    if (!offline) return;
    const h = window.setInterval(() => void load(), RETRY_MS);
    return () => window.clearInterval(h);
  }, [offline, load]);

  if (account) return <App account={account} notice={offline ? <Offline onRetry={load} /> : undefined} />;
  if (!error) return null;
  return (
    <>
      <Background />
      <Titlebar />
      <main className="login-screen"><Blocked error={error} onRetry={load} /></main>
    </>
  );
}

function Blocked({ error, onRetry }: { error: ApiError; onRetry(): Promise<void> }) {
  const { t } = useI18n();
  if (error.code === 'service.offline') return <Offline onRetry={onRetry} />;
  return (
    <Card title={t('service.blockedTitle')} icon={ShieldAlert}>
      <div className="login-flow">
      <p>{errorText(t, error)}</p>
      {error.code === 'service.notAllowed' && <p className="field-hint">{t('service.notAllowedHint')} <code>kyrios-chronos-service cli access grant</code></p>}
      <Button icon={RefreshCw} onClick={() => void onRetry()}>{t('common.retry')}</Button>
      </div>
    </Card>
  );
}

/** Serviço parado: a janela não assume o agendamento, então diz o que falta. */
function Offline({ onRetry }: { onRetry(): Promise<void> }) {
  const { t } = useI18n();
  const [state, setState] = useState<ServiceState | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  useEffect(() => { api.service.status().then((s) => setState(s.state), () => undefined); }, []);
  const start = async () => {
    setBusy(true);
    setMessage(null);
    try {
      setState((await api.service.control('start')).state);
      await onRetry();
    } catch (e) { setMessage(errorText(t, e)); } finally { setBusy(false); }
  };
  return (
    <Card title={t('service.offlineTitle')} icon={ServerOff}>
      <div className="login-flow">
      <p>{state === 'notInstalled' ? t('service.offlineNotInstalled') : t('service.offlineBody')}</p>
      {message && <Callout tone="red">{message}</Callout>}
      <div className="list-item-actions">
        {state === 'stopped' && <Button variant="primary" icon={Play} disabled={busy} title={t('service.uacHint')} onClick={() => void start()}>{t('service.start')}</Button>}
        <Button icon={RefreshCw} disabled={busy} onClick={() => void onRetry()}>{t('common.retry')}</Button>
      </div>
      </div>
    </Card>
  );
}
