import { useEffect, useRef, useState } from 'react';
import { ExternalLink, LogIn } from 'lucide-react';
import { api } from '../../api/client';
import type { WebLoginStart } from '../../api/types';
import { Button, Callout, Card } from '../../components/ui';
import { Background } from '../../components/layout/Background';
import { useI18n, type MessageKey } from '../../i18n';
import { errorText } from '../../lib/format';

/** O endereço vem do servidor, que o recebeu do GitHub: só vira link se for do GitHub. */
export const isGithubUrl = (u: string) => /^https:\/\/github\.com\//.test(u);

const END: Record<string, MessageKey> = { expired: 'web.login.expired', denied: 'web.login.denied', forbidden: 'web.login.forbidden' };

/** Login do painel por GitHub Device Flow: o navegador só vê o código curto;
 *  o `device_code` fica no servidor. */
export function LoginPage({ onDone }: { onDone(): void }) {
  const { t } = useI18n();
  const [flow, setFlow] = useState<WebLoginStart | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const poll = (f: WebLoginStart, every: number) => {
    timer.current = window.setTimeout(async () => {
      try {
        const r = await api.web.loginPoll(f.handle);
        if (r.status === 'done') return onDone();
        if (r.status === 'pending') return poll(f, Math.max(r.interval, 1));
        setFlow(null);
        setMessage(t(END[r.status]));
      } catch (e) {
        setFlow(null);
        setMessage(errorText(t, e));
      }
    }, every * 1000);
  };

  const start = async () => {
    setBusy(true);
    setMessage(null);
    try {
      const f = await api.web.loginStart();
      setFlow(f);
      poll(f, Math.max(f.interval, 1));
    } catch (e) {
      setMessage(errorText(t, e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <Background />
      <main className="login-screen">
        <div className="login-brand"><img src="/assets/tray-32.png" alt="" /><span>{t('app.name')}</span></div>
        <Card title={t('web.login.title')} icon={LogIn}>
          <p>{t('web.login.intro')}</p>
          {message && <Callout tone="red">{message}</Callout>}
          {flow ? (
            <div className="login-flow">
              <div className="field-hint">{t('web.login.code')}</div>
              <div className="login-code" aria-live="polite">{flow.userCode}</div>
              {isGithubUrl(flow.verificationUri) && (
                <a className="btn" data-variant="primary" href={flow.verificationUri} target="_blank" rel="noopener noreferrer"><ExternalLink aria-hidden />{t('web.login.open')}</a>
              )}
              <div className="field-hint">{t('web.login.waiting')}</div>
            </div>
          ) : (
            <Button variant="primary" icon={LogIn} disabled={busy} onClick={() => void start()}>{message ? t('web.login.again') : t('web.login.start')}</Button>
          )}
        </Card>
      </main>
    </>
  );
}
