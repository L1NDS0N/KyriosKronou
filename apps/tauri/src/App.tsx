import { useEffect, useState } from 'react';
import { LogOut } from 'lucide-react';
import { api, EVENTS, isWeb, UNAUTHORIZED_EVENT, webAuth, type WebMe } from './api/client';
import { useEvent } from './hooks/useEvent';
import { ROUTES, webRoutes, type Route, type RouteId } from './app/routes';
import { WebLogin } from './features/web/WebLogin';
import { EmptyState } from './components/ui/EmptyState';
import { AppShell } from './components/layout/AppShell';
import { SchedulerPill } from './components/layout/SchedulerPill';
import { UpdatePill } from './components/layout/UpdatePill';
import { useI18n, type Lang } from './i18n';

const LANGS: { code: Lang; label: string }[] = [
  { code: 'pt-BR', label: 'PT' },
  { code: 'en', label: 'EN' },
];

const UPDATE_CHECK_DELAY_MS = 15_000;

/** No build web, ninguém passa sem sessão: o servidor também recusa, isto é só a tela. */
export function App() {
  return isWeb ? <WebApp /> : <Shell routes={ROUTES} />;
}

function WebApp() {
  const { t } = useI18n();
  const [me, setMe] = useState<WebMe | null | undefined>(undefined);
  const refresh = () => webAuth.me().then(setMe, () => setMe(null));
  useEffect(() => {
    void refresh();
    const out = () => setMe(null);
    window.addEventListener(UNAUTHORIZED_EVENT, out);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, out);
  }, []);
  if (me === undefined) return null;
  if (me === null) return <WebLogin onSignedIn={() => void refresh()} />;
  const routes = webRoutes(me.scopes);
  if (routes.length === 0) return <EmptyState icon={LogOut} title={t('web.noScreens')} />;
  const logout = () => void webAuth.logout().finally(() => setMe(null));
  return <Shell routes={routes} user={me} onLogout={logout} />;
}

function Shell({ routes, user, onLogout }: { routes: readonly Route[]; user?: WebMe; onLogout?: () => void }) {
  const { t, lang, setLang } = useI18n();
  const [route, setRoute] = useState<RouteId>(routes[0].id as RouteId);
  // A bandeja leva direto a uma tela.
  useEvent<string>(EVENTS.trayNavigate, (id) => { if (ROUTES.some((r) => r.id === id)) setRoute(id as RouteId); });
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
  const current = routes.find((r) => r.id === route) ?? routes[0];
  const Page = current.component;

  const topbarRight = (
    <>
      {!isWeb && <UpdatePill onOpen={() => setRoute('settings')} />}
      <SchedulerPill />
      {LANGS.map((l) => (
        <button key={l.code} type="button" className="btn" data-size="sm" aria-pressed={lang === l.code} data-variant={lang === l.code ? 'primary' : undefined} onClick={() => setLang(l.code)}>
          {l.label}
        </button>
      ))}
      {user && (
        <button type="button" className="btn" data-size="sm" title={t('web.signedAs', { login: user.login })} onClick={onLogout}>
          <LogOut aria-hidden /> {t('web.logout')}
        </button>
      )}
    </>
  );

  return (
    <AppShell route={route} onNavigate={setRoute} routes={routes} title={t(current.label)} topbarRight={topbarRight}>
      <Page />
    </AppShell>
  );
}
