import { useEffect, useRef, useState } from 'react';
import { ExternalLink, UserCheck } from 'lucide-react';
import { webAuth, type WebFlow } from '../../api/client';
import { Button } from '../../components/ui/Button';
import { Card } from '../../components/ui/Card';
import { Background } from '../../components/layout/Background';
import { useI18n, type MessageKey } from '../../i18n';
import { errorText } from '../../lib/format';

type Ended = 'forbidden' | 'denied' | 'expired';

/** Login do painel por GitHub Device Flow: o servidor guarda o device_code. */
export function WebLogin({ onSignedIn }: { onSignedIn: () => void }) {
  const { t } = useI18n();
  const [flow, setFlow] = useState<WebFlow | null>(null);
  const [ended, setEnded] = useState<Ended | null>(null);
  const [error, setError] = useState<string | null>(null);
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const poll = (f: WebFlow, interval: number) => {
    timer.current = window.setTimeout(async () => {
      try {
        const r = await webAuth.poll(f.handle);
        if (r.status === 'pending') return poll(f, r.interval);
        if (r.status === 'done') return onSignedIn();
        setFlow(null);
        setEnded(r.status);
      } catch (e) {
        setFlow(null);
        setError(errorText(t, e));
      }
    }, interval * 1000);
  };

  const start = async () => {
    setEnded(null);
    setError(null);
    try {
      const f = await webAuth.start();
      setFlow(f);
      poll(f, f.interval);
    } catch (e) {
      setError(errorText(t, e));
    }
  };

  return (
    <div className="web-login">
      <Background />
      <Card title={`${t('app.name')} · ${t('web.title')}`} icon={UserCheck}>
        {flow ? (
          <>
            <p>{t('web.code')}</p>
            <p className="user-code" data-testid="web-user-code">{flow.userCode}</p>
            <p>
              <a className="btn" data-variant="outline" href={flow.verificationUri} target="_blank" rel="noreferrer noopener">
                <ExternalLink /> {t('web.open')}
              </a>
            </p>
            <p className="muted">{t('web.waiting')}</p>
          </>
        ) : (
          <>
            <p className="muted">{t('web.desc')}</p>
            {ended && <p className="field-error" role="alert">{t(`web.${ended}` as MessageKey)}</p>}
            {error && <p className="field-error" role="alert">{error}</p>}
            <Button variant="primary" icon={UserCheck} onClick={() => void start()}>
              {ended || error ? t('web.retry') : t('web.signIn')}
            </Button>
          </>
        )}
      </Card>
    </div>
  );
}
