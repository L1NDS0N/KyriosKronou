import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { LogOut } from 'lucide-react';
import { api, EVENTS, isWeb } from './api/client';
import type { ServiceAccount, WebMe } from './api/types';
import { useEvent } from './hooks/useEvent';
import { visibleRoutes, type RouteId } from './app/routes';
import { AccountContext, NavigationContext } from './app/navigation';
import { AppShell } from './components/layout/AppShell';
import { SchedulerPill } from './components/layout/SchedulerPill';
import { UpdatePill } from './components/layout/UpdatePill';
import { useI18n, type Lang } from './i18n';
import { RunStatusBar } from './features/runs/RunStatusBar';
import { useExternalLinks } from './hooks/useExternalLinks';

const LANGS: { code: Lang; label: string }[] = [
  { code: 'pt-BR', label: 'PT' },
  { code: 'en', label: 'EN' },
];

const UPDATE_CHECK_DELAY_MS = 15_000;

interface Props {
  /** Só no painel web: escopos da conta e botão de sair. */
  me?: WebMe;
  onLogout?(): void;
  /** Só na janela pelo serviço: a conta do Windows. */
  account?: ServiceAccount;
  /** Aviso acima da tela (serviço parado). */
  notice?: ReactNode;
}

export function App({ me, onLogout, account, notice }: Props = {}) {
  const { t, lang, setLang } = useI18n();
  const routes = useMemo(() => visibleRoutes(isWeb, me?.scopes ?? account?.scopes), [me, account]);
  const [route, setRoute] = useState<RouteId>((routes[0]?.id ?? 'dashboard') as RouteId);
  // No navegador o link já abre fora do painel; a política é da janela.
  useExternalLinks(!isWeb);
  // A bandeja leva direto a uma tela.
  useEvent<string>(EVENTS.trayNavigate, (id) => { if (routes.some((r) => r.id === id)) setRoute(id as RouteId); });
  // Menu da bandeja no idioma da janela; reenviado quando o idioma muda.
  useEffect(() => {
    if (isWeb) return;
    void api.tray.setLabels({
      tooltip: t('app.name'), show: t('tray.show'), runTask: t('tray.runTask'), noTasks: t('tray.noTasks'),
      runBackup: t('tray.runBackup'), noBackups: t('tray.noBackups'), sync: t('nav.sync'), retention: t('nav.retention'),
      network: t('nav.network'), logs: t('nav.logs'), settings: t('nav.settings'), closeToTray: t('tray.closeToTray'), quit: t('tray.quit'),
    }).catch(() => undefined);
  }, [t]);
  // Confere em silêncio pouco depois de abrir; bloqueado (dev, sem chave)
  // só aparece em Configurações.
  useEffect(() => {
    if (isWeb) return;
    const h = window.setTimeout(() => void api.update.check().catch(() => undefined), UPDATE_CHECK_DELAY_MS);
    return () => window.clearTimeout(h);
  }, []);
  const navigate = (id: string) => { if (routes.some((r) => r.id === id)) setRoute(id as RouteId); };
  const current = routes.find((r) => r.id === route) ?? routes[0];
  const Page = current?.component;

  const topbarRight = (
    <>
      {!isWeb && <UpdatePill onOpen={() => setRoute('settings')} />}
      <SchedulerPill />
      {account && <span className="pill" title={t('service.viaHint')}>{account.name}</span>}
      {me && <span className="pill" title={me.name}>{t('web.signedAs', { login: me.login })}</span>}
      {LANGS.map((l) => (
        <button key={l.code} type="button" className="btn" data-size="sm" aria-pressed={lang === l.code} data-variant={lang === l.code ? 'primary' : undefined} onClick={() => setLang(l.code)}>
          {l.label}
        </button>
      ))}
      {onLogout && (
        <button type="button" className="btn" data-size="sm" onClick={onLogout}><LogOut aria-hidden />{t('web.logout')}</button>
      )}
    </>
  );

  return (
    <AppShell route={route} routes={routes} onNavigate={setRoute} title={current ? t(current.label) : ''} topbarRight={topbarRight} footer={!(me ?? account) || (me ?? account)?.scopes.includes('runs:view') ? <RunStatusBar /> : undefined}>
      {notice}
      {Page ? <NavigationContext.Provider value={navigate}><AccountContext.Provider value={account}><Page /></AccountContext.Provider></NavigationContext.Provider> : <p className="field-hint">{t('web.forbidden')}</p>}
    </AppShell>
  );
}
