import { useEffect, useState } from 'react';
import { api, EVENTS } from './api/client';
import { useEvent } from './hooks/useEvent';
import { ROUTES, type RouteId } from './app/routes';
import { NavigationContext } from './app/navigation';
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

export function App() {
  const { t, lang, setLang } = useI18n();
  const [route, setRoute] = useState<RouteId>('dashboard');
  useExternalLinks();
  // A bandeja leva direto a uma tela.
  useEvent<string>(EVENTS.trayNavigate, (id) => { if (ROUTES.some((r) => r.id === id)) setRoute(id as RouteId); });
  // Menu da bandeja no idioma da janela; reenviado quando o idioma muda.
  useEffect(() => {
    void api.tray.setLabels({
      tooltip: t('app.name'), show: t('tray.show'), runTask: t('tray.runTask'), noTasks: t('tray.noTasks'),
      runBackup: t('tray.runBackup'), noBackups: t('tray.noBackups'), sync: t('nav.sync'), retention: t('nav.retention'),
      network: t('nav.network'), logs: t('nav.logs'), settings: t('nav.settings'), closeToTray: t('tray.closeToTray'), quit: t('tray.quit'),
    }).catch(() => undefined);
  }, [t]);
  // Confere em silêncio pouco depois de abrir; bloqueado (dev, sem chave)
  // só aparece em Configurações.
  useEffect(() => {
    const h = window.setTimeout(() => void api.update.check().catch(() => undefined), UPDATE_CHECK_DELAY_MS);
    return () => window.clearTimeout(h);
  }, []);
  const navigate = (id: string) => { if (ROUTES.some((r) => r.id === id)) setRoute(id as RouteId); };
  const current = ROUTES.find((r) => r.id === route) ?? ROUTES[0];
  const Page = current.component;

  const topbarRight = (
    <>
      <UpdatePill onOpen={() => setRoute('settings')} />
      <SchedulerPill />
      {LANGS.map((l) => (
        <button key={l.code} type="button" className="btn" data-size="sm" aria-pressed={lang === l.code} data-variant={lang === l.code ? 'primary' : undefined} onClick={() => setLang(l.code)}>
          {l.label}
        </button>
      ))}
    </>
  );

  return (
    <AppShell route={route} onNavigate={setRoute} title={t(current.label)} topbarRight={topbarRight} footer={<RunStatusBar />}>
      <NavigationContext.Provider value={navigate}><Page /></NavigationContext.Provider>
    </AppShell>
  );
}
