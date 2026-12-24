import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { isTauri, isWeb } from './api/client';
import { DesktopRoot } from './features/desktop/DesktopRoot';
import { WebRoot } from './features/web/WebRoot';
import { I18nProvider } from './i18n';
import { installRendererErrorLog } from './lib/rendererErrors';
// Fontes empacotadas: o CSP não deixa buscar no Google Fonts, e o app
// precisa da mesma tipografia offline (servidor sem internet).
import '@fontsource-variable/inter';
import '@fontsource/jetbrains-mono/400.css';
import '@fontsource/jetbrains-mono/500.css';
import './styles/index.css';

installRendererErrorLog();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <I18nProvider>
      {isWeb ? <WebRoot /> : isTauri ? <DesktopRoot /> : <App />}
    </I18nProvider>
  </StrictMode>,
);
