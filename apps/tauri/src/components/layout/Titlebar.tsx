import { Minus, Square, X } from 'lucide-react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { isTauri } from '../../api/client';
import { useI18n } from '../../i18n';

const win = () => (isTauri ? getCurrentWindow() : null);

/** Barra própria (a janela é sem decoração). `data-tauri-drag-region` arrasta. */
export function Titlebar() {
  const { t } = useI18n();
  return (
    <div className="titlebar" data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <div className="titlebar-logo"><img src="/assets/tray-32.png" alt="" /></div>
        <span className="brand-name" data-tauri-drag-region>{t('app.name')}</span>
      </div>
      {/* No navegador a janela é do navegador: sem minimizar/fechar próprios. */}
      {isTauri && <div className="titlebar-buttons">
        <button type="button" className="tb-btn" aria-label={t('titlebar.minimize')} onClick={() => win()?.minimize()}><Minus size={13} /></button>
        <button type="button" className="tb-btn" aria-label={t('titlebar.maximize')} onClick={() => win()?.toggleMaximize()}><Square size={13} /></button>
        <button type="button" className="tb-btn" data-tone="danger" aria-label={t('titlebar.close')} onClick={() => win()?.close()}><X size={13} /></button>
      </div>}
    </div>
  );
}
