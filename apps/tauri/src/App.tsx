import { useState } from 'react';
import { isTauri } from './api/client';
import { ROUTES, type RouteId } from './app/routes';
import { AppShell } from './components/layout/AppShell';
import { useI18n, type Lang } from './i18n';

const LANGS: { code: Lang; label: string }[] = [
  { code: 'pt-BR', label: 'PT' },
  { code: 'en', label: 'EN' },
];

export function App() {
  const { t, lang, setLang } = useI18n();
  const [route, setRoute] = useState<RouteId>('dashboard');
  const current = ROUTES.find((r) => r.id === route) ?? ROUTES[0];
  const Page = current.component;

  const topbarRight = (
    <>
      <div className="pill"><span className="pill-dot" />{isTauri ? t('app.schedulerOn') : t('app.browserPreview')}</div>
      {LANGS.map((l) => (
        <button key={l.code} type="button" className="btn" data-size="sm" aria-pressed={lang === l.code} data-variant={lang === l.code ? 'primary' : undefined} onClick={() => setLang(l.code)}>
          {l.label}
        </button>
      ))}
    </>
  );

  return (
    <AppShell route={route} onNavigate={setRoute} title={t(current.label)} topbarRight={topbarRight}>
      <Page />
    </AppShell>
  );
}
