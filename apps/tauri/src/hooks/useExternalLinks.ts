import { useEffect } from 'react';
import { api } from '../api/client';
import { isApiError } from '../api/types';
import { useI18n } from '../i18n';
import { maybeKey } from '../lib/format';

/** Link para fora do app abre no navegador do sistema, nunca na janela.
 *  O backend recusa navegar a janela para fora (`links.rs`) e o WebView já
 *  nega janela nova; isto aqui faz o clique funcionar em vez de não fazer
 *  nada, e mostra o motivo quando o link é recusado (`file:`, caminho…). */
export function useExternalLinks(enabled = true) {
  const { t } = useI18n();
  useEffect(() => {
    if (!enabled) return;
    const onClick = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.('a[href]');
      if (!(a instanceof HTMLAnchorElement)) return;
      const href = a.getAttribute('href') ?? '';
      // Âncora da própria página continua interna.
      if (href.startsWith('#')) return;
      e.preventDefault();
      api.links.openExternal(a.href).catch((err) => {
        window.alert(isApiError(err) ? maybeKey(t, err.message) : t('link.openFailed'));
      });
    };
    document.addEventListener('click', onClick, true);
    return () => document.removeEventListener('click', onClick, true);
  }, [t, enabled]);
}
