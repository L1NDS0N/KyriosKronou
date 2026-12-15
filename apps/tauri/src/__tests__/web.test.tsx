import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { UNAUTHORIZED_EVENT, webCall, webRoute } from '../api/web';
import { visibleRoutes } from '../app/routes';
import { expandScopes, scopesToSave } from '../features/settings/webScopes';
import { WebAccessCard } from '../features/settings/WebAccessCard';
import { mergeSamples } from '../features/monitor/MonitorPage';
import { isGithubUrl } from '../features/web/LoginPage';
import type { MetricSample } from '../api/types';

const SCREENS = ['monitor', 'tasks', 'logs'];
const ACTIONS = ['view', 'write', 'run', 'delete'];

function fakeFetch(responses: Record<string, { status: number; body?: unknown }>) {
  const calls: { url: string; init: RequestInit }[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    const r = responses[`${init.method} ${url}`] ?? { status: 404, body: { code: 'web.notFound', message: '' } };
    return new Response(r.body === undefined ? '' : JSON.stringify(r.body), { status: r.status });
  }));
  return calls;
}

describe('transporte web', () => {
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('mapeia comandos para rotas e codifica ids', () => {
    expect(webRoute('delete_task', { id: '../../auth/logout' })).toEqual({ method: 'DELETE', path: '/api/tasks/..%2F..%2Fauth%2Flogout' });
    expect(webRoute('list_history', { limit: 50, taskId: 'a b' })).toEqual({ method: 'GET', path: '/api/history?limit=50&task=a%20b' });
    expect(webRoute('network_authorize', { deviceId: 'AB-CD', name: 'pc' })).toEqual({ method: 'POST', path: '/api/network/devices/AB-CD/authorize', body: { name: 'pc' } });
    // O que depende da máquina não tem rota.
    for (const cmd of ['nssm_apply', 'service_control', 'update_install', 'export_logs', 'set_tray_labels', 'web_access_set_server', 'network_login_start']) {
      expect(webRoute(cmd)).toBeNull();
    }
  });

  it('comando da janela é recusado sem ir à rede', async () => {
    const calls = fakeFetch({});
    await expect(webCall('nssm_apply', {})).rejects.toEqual({ code: 'web.desktopOnly', message: 'nssm_apply' });
    expect(calls).toHaveLength(0);
  });

  it('escrita leva o token CSRF de /api/me; leitura não', async () => {
    const calls = fakeFetch({
      'GET /api/me': { status: 200, body: { githubId: 1, login: 'ana', name: '', avatar: '', scopes: ['tasks:run'], csrf: 'tok123' } },
      'POST /api/tasks/x/run': { status: 200, body: { id: 'h1' } },
      'GET /api/tasks': { status: 200, body: [] },
    });
    await webCall('web_me');
    await webCall('run_task_now', { id: 'x' });
    await webCall('list_tasks');
    const headers = (i: number) => calls[i].init.headers as Record<string, string>;
    expect(headers(1)['X-CSRF-Token']).toBe('tok123');
    expect(calls[1].init.credentials).toBe('same-origin');
    expect(headers(2)['X-CSRF-Token']).toBeUndefined();
  });

  it('erro sai como { code, message } e 401 avisa a raiz', async () => {
    fakeFetch({
      'GET /api/backups': { status: 403, body: { error: 'forbidden', code: 'web.forbidden', message: '' } },
      'GET /api/tasks': { status: 401, body: { error: 'unauthorized', code: 'web.unauthorized', message: '' } },
    });
    await expect(webCall('list_backup_profiles')).rejects.toEqual({ code: 'web.forbidden', message: '' });
    const seen = vi.fn();
    window.addEventListener(UNAUTHORIZED_EVENT, seen);
    await expect(webCall('list_tasks')).rejects.toMatchObject({ code: 'web.unauthorized' });
    expect(seen).toHaveBeenCalledTimes(1);
    window.removeEventListener(UNAUTHORIZED_EVENT, seen);
  });
});

describe('telas por superfície e escopo', () => {
  it('web: sem Configurações, com Monitor só com escopo; janela: sem Monitor', () => {
    const ids = (r: { id: string }[]) => r.map((x) => x.id);
    expect(ids(visibleRoutes(true, ['tasks:view', 'monitor:view']))).toEqual(['monitor', 'tasks']);
    expect(ids(visibleRoutes(true, []))).toEqual([]);
    // Calendário na web com o próprio escopo (o servidor filtra cada tipo).
    expect(ids(visibleRoutes(true, ['tasks:view', 'calendar:view']))).toEqual(['tasks', 'calendar']);
    const desktop = ids(visibleRoutes(false));
    expect(desktop).toContain('settings');
    expect(desktop).not.toContain('monitor');
  });

  it('escopos expandem como no servidor e a grade grava o mínimo', () => {
    expect([...expandScopes(['tasks'], SCREENS, ACTIONS)]).toEqual(['tasks:view', 'tasks:write', 'tasks:run', 'tasks:delete']);
    expect(expandScopes(['*:view'], SCREENS, ACTIONS)).toEqual(new Set(['monitor:view', 'tasks:view', 'logs:view']));
    expect(expandScopes(['*'], SCREENS, ACTIONS).size).toBe(12);
    expect(expandScopes(['nada:view'], SCREENS, ACTIONS).size).toBe(0);
    expect(scopesToSave(true, new Set(), SCREENS, ACTIONS)).toEqual(['*']);
    expect(scopesToSave(false, new Set(['logs:view', 'monitor:view', 'lixo']), SCREENS, ACTIONS)).toEqual(['monitor:view', 'logs:view']);
  });

  it('monitor junta amostras sem repetir e link do login só se for do GitHub', () => {
    const s = (t: number) => ({ t } as MetricSample);
    expect(mergeSamples([s(1), s(2)], [s(2), s(3)]).map((x) => x.t)).toEqual([1, 2, 3]);
    expect(isGithubUrl('https://github.com/login/device')).toBe(true);
    expect(isGithubUrl('https://github.com.evil.example/login')).toBe(false);
    expect(isGithubUrl('javascript:alert(1)')).toBe(false);
  });
});

describe('WebAccessCard (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  const setup = async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><WebAccessCard /></I18nProvider>);
    await screen.findByText('operador');
  };

  it('ligar mostra onde escuta; bindAll avisa', async () => {
    await setup();
    expect(screen.getByRole('status').textContent).toBe('Desligado.');
    fireEvent.click(screen.getByRole('switch', { name: 'Painel web ligado' }));
    await screen.findByText('Escutando em 127.0.0.1:7600 (por esta janela).');
    fireEvent.click(screen.getByRole('switch', { name: 'Aceitar conexões de outras máquinas' }));
    await screen.findByText('Escutando em 0.0.0.0:7600 (por esta janela).');
    expect(screen.getByRole('alert').textContent).toContain('todas as interfaces');
  });

  it('adiciona conta sem escopo e recusa login inválido traduzido', async () => {
    await setup();
    const add = vi.spyOn(api.webAccess, 'addUser');
    fireEvent.change(screen.getByLabelText('login do GitHub'), { target: { value: 'nome inválido' } });
    fireEvent.click(screen.getByRole('button', { name: 'Adicionar' }));
    await screen.findByText('Login do GitHub inválido.');
    fireEvent.change(screen.getByLabelText('login do GitHub'), { target: { value: '@Bruno' } });
    fireEvent.click(screen.getByRole('button', { name: 'Adicionar' }));
    await screen.findByText('bruno');
    expect(add).toHaveBeenLastCalledWith('@Bruno');
    await screen.findByText('Permissões de bruno');
  });

  it('grade de permissões grava os escopos marcados', async () => {
    await setup();
    fireEvent.click(screen.getByText('operador'));
    await screen.findByText('Permissões de operador');
    const set = vi.spyOn(api.webAccess, 'setScopes');
    const group = screen.getByRole('group', { name: 'Permissões de operador' });
    const logsDelete = group.querySelectorAll('.perm-screen')[9].querySelectorAll('input')[3] as HTMLInputElement;
    fireEvent.click(logsDelete);
    fireEvent.click(screen.getAllByRole('button', { name: 'Salvar' }).at(-1)!);
    await waitFor(() => expect(set).toHaveBeenCalled());
    const [login, scopes] = set.mock.calls[0];
    expect(login).toBe('operador');
    expect(scopes).toContain('logs:delete');
    expect(scopes).toContain('tasks:run');
    expect(scopes).toContain('monitor:view');
    expect(scopes).not.toContain('tasks:write');
  });
});
