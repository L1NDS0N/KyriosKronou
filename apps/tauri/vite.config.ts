import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Dois builds do mesmo React:
//  - padrão: a janela do Tauri (dist/);
//  - `--mode web`: o painel servido pelo kyrios-web (dist-web/). O
//    `client.ts` escolhe o transporte por `import.meta.env.MODE`, então o
//    ramo da janela nem entra no pacote web.
export default defineConfig(({ mode }) => {
  const web = mode === 'web';
  return {
    plugins: [react()],
    clearScreen: false,
    // Porta fixa: tauri.conf.json aponta devUrl para ela. Na web, o dev
    // repassa a API para um kyrios-web local sem trocar o Host (a checagem de
    // mesma origem do servidor compara Origin com Host).
    server: {
      port: web ? 1421 : 1420,
      strictPort: true,
      watch: { ignored: ['**/src-tauri/**', '**/crates/**'] },
      proxy: web ? { '/api': 'http://127.0.0.1:7600', '/auth': 'http://127.0.0.1:7600' } : undefined,
    },
    build: {
      target: 'es2022',
      outDir: web ? 'dist-web' : 'dist',
      // O CSP do painel é `default-src 'self'`: nada de data: embutido.
      assetsInlineLimit: web ? 0 : undefined,
    },
    test: { environment: 'jsdom' },
  };
});
