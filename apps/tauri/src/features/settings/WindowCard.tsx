import { AppWindow } from 'lucide-react';
import { useState } from 'react';
import { api, EVENTS } from '../../api/client';
import type { WindowPrefs } from '../../api/types';
import { Callout, Card, Toggle } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useEvent } from '../../hooks/useEvent';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

export function WindowCard() {
  const { t } = useI18n();
  const prefs = useAsync(() => api.window.prefs());
  const [error, setError] = useState<string | null>(null);
  // O "fechar para a bandeja" também muda pelo menu da bandeja.
  useEvent(EVENTS.settingsChanged, () => void prefs.reload());

  const set = async (patch: Partial<WindowPrefs>) => {
    if (!prefs.data) return;
    setError(null);
    try { await api.window.setPrefs({ ...prefs.data, ...patch }); } catch (e) { setError(errorText(t, e)); }
    void prefs.reload();
  };

  const p = prefs.data;
  return (
    <Card title={t('settings.window.title')} icon={AppWindow}>
      {error && <Callout tone="red">{error}</Callout>}
      {p && (
        <>
          <div className="setting-row">
            <div><div className="setting-label">{t('settings.window.closeToTray')}</div><div className="field-hint">{t('settings.window.closeToTrayHint')}</div></div>
            <Toggle label={t('settings.window.closeToTray')} checked={p.closeToTray} onChange={(v) => void set({ closeToTray: v })} />
          </div>
          <div className="setting-row">
            <div><div className="setting-label">{t('settings.window.autostart')}</div><div className="field-hint">{t('settings.window.autostartHint')}</div></div>
            <Toggle label={t('settings.window.autostart')} checked={p.autostart} onChange={(v) => void set({ autostart: v })} />
          </div>
        </>
      )}
    </Card>
  );
}
