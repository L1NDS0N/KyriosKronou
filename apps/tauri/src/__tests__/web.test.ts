import { describe, expect, it } from 'vitest';
import { webRoutes } from '../app/routes';

describe('painel web', () => {
  it('mostra só as telas com escopo de leitura e nunca as exclusivas do app (Configurações)', () => {
    expect(webRoutes(['tasks:view', 'logs:write']).map((r) => r.id)).toEqual(['tasks']);
    expect(webRoutes([])).toEqual([]);
    const all = webRoutes(['monitor', 'tasks', 'backups', 'sync', 'retention', 'network', 'services', 'history', 'logs'].map((s) => `${s}:view`)).map((r) => r.id);
    expect(all).not.toContain('settings');
    expect(all).toContain('services');
    expect(all).toContain('network');
    expect(all).toContain('dashboard');
  });
});
