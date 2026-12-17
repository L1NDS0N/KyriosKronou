import { useCallback, useEffect, useState } from 'react';
import { App } from '../../App';
import { api } from '../../api/client';
import type { WebMe } from '../../api/types';
import { UNAUTHORIZED_EVENT } from '../../api/web';
import { useI18n } from '../../i18n';
import { setRunsAllowed } from '../runs/store';
import { LoginPage } from './LoginPage';

/** Raiz do painel web: sem sessão, a tela de login; com sessão, o mesmo app
 *  da janela, filtrado pelos escopos da conta. */
export function WebRoot() {
  const { t } = useI18n();
  const [me, setMe] = useState<WebMe | null | undefined>(undefined);
  const load = useCallback(async () => {
    try {
      const m = await api.web.me();
      setRunsAllowed(m.scopes.includes('runs:view'));
      setMe(m);
    } catch { setMe(null); }
  }, []);
  useEffect(() => { void load(); }, [load]);
  // Sessão caída no meio (expirou, conta removida): volta ao login.
  useEffect(() => {
    const off = () => setMe(null);
    window.addEventListener(UNAUTHORIZED_EVENT, off);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, off);
  }, []);
  const logout = async () => {
    try { await api.web.logout(); } finally { setMe(null); }
  };

  if (me === undefined) return <p className="field-hint">{t('common.loading')}</p>;
  if (me === null) return <LoginPage onDone={() => void load()} />;
  return <App me={me} onLogout={() => void logout()} />;
}
