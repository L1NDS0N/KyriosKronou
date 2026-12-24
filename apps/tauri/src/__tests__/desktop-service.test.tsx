// A janela pelo serviço (`--via-service`): para onde vai cada comando e o que
// aparece quando o serviço não atende ou a conta não pode.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import clientSource from '../api/client.ts?raw';
import rustSource from '../../src-tauri/src/lib.rs?raw';

const invoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (cmd: string, args?: unknown) => invoke(cmd, args) }));

import { api } from '../api/client';
import { SERVICE_EVENT, WINDOW_COMMANDS, serviceRoute } from '../api/desktop';
import { DesktopRoot, ServiceRoot } from '../features/desktop/DesktopRoot';
import { I18nProvider } from '../i18n';
import { resetRunsStore } from '../features/runs/store';

const wrap = (ui: React.ReactNode) => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  return render(<I18nProvider>{ui}</I18nProvider>);
};
const commands = [...new Set([...clientSource.matchAll(/call<[^(]*>\('([a-z_]+)'/g)].map((m) => m[1]!))];
const webOnly = /^(web_me|web_login|web_logout|metrics_)/;

describe('rotas do modo serviço', () => {
  it('todo comando da janela tem destino: rota do serviço ou lista da janela', () => {
    expect(commands.length).toBeGreaterThan(90);
    const lost = commands.filter((c) => !webOnly.test(c) && !WINDOW_COMMANDS.has(c) && !serviceRoute(c, {}));
    expect(lost).toEqual([]);
  });

  it('o que fica na janela existe no Rust dela', () => {
    for (const c of WINDOW_COMMANDS) expect(rustSource).toContain(`::${c},`);
  });

  it('ids e logins não viram outra rota', () => {
    expect(serviceRoute('web_user_remove', { login: '../x' })?.path).toBe('/local/web-access/users/..%2Fx');
    expect(serviceRoute('export_tasks', {})).toBeNull();
    expect(serviceRoute('list_tasks')).toEqual({ method: 'GET', path: '/api/tasks' });
  });
});

describe('desktopCall', () => {
  beforeEach(() => { vi.resetModules(); invoke.mockReset(); });

  it('no modo direto chama o comando como sempre', async () => {
    invoke.mockImplementation(async (cmd: string) => (cmd === 'window_backend' ? 'direct' : []));
    const { desktopCall } = await import('../api/desktop');
    await desktopCall('list_tasks');
    expect(invoke).toHaveBeenLastCalledWith('list_tasks', {});
  });

  it('no modo serviço pede ao serviço e avisa quando ele some e volta', async () => {
    let up = true;
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'window_backend') return 'service';
      if (!up) throw { code: 'service.offline', message: '' };
      return [];
    });
    const { desktopCall } = await import('../api/desktop');
    const seen: boolean[] = [];
    const on = (e: Event) => seen.push((e as CustomEvent<boolean>).detail);
    window.addEventListener(SERVICE_EVENT, on);
    await desktopCall('create_task', { input: { name: 'x' } });
    expect(invoke).toHaveBeenLastCalledWith('service_request', { method: 'POST', path: '/api/tasks', body: { name: 'x' } });
    await desktopCall('service_status');
    expect(invoke).toHaveBeenLastCalledWith('service_status', {});
    up = false;
    await expect(desktopCall('list_tasks')).rejects.toMatchObject({ code: 'service.offline' });
    await expect(desktopCall('list_tasks')).rejects.toBeTruthy();
    up = true;
    await desktopCall('list_tasks');
    window.removeEventListener(SERVICE_EVENT, on);
    expect(seen).toEqual([false, true]);
  });
});

describe('raiz da janela', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers(); resetRunsStore(); });

  it('modo direto: o app de sempre, sem perguntar pela conta', async () => {
    vi.spyOn(api.backend, 'mode').mockResolvedValue('direct');
    const account = vi.spyOn(api.backend, 'account');
    wrap(<DesktopRoot />);
    expect((await screen.findAllByText('Configurações')).length).toBeGreaterThan(0);
    expect(account).not.toHaveBeenCalled();
  });

  it('conta com escopos vê só as telas dela, e nas configurações nada do que é de acesso total', async () => {
    vi.spyOn(api.backend, 'account').mockResolvedValue({ name: 'LOJA\\ana', full: false, scopes: ['tasks:view'] });
    wrap(<ServiceRoot />);
    expect(await screen.findByText('LOJA\\ana')).toBeTruthy();
    expect(screen.queryByText('Backups')).toBeNull();
    fireEvent.click(screen.getByText('Configurações'));
    expect(await screen.findByText('Serviço do Windows')).toBeTruthy();
    expect(screen.queryByText('Acesso web')).toBeNull();
  });

  it('conta não liberada: diz o que fazer, sem mostrar o app', async () => {
    vi.spyOn(api.backend, 'account').mockRejectedValue({ code: 'service.notAllowed', message: '' });
    wrap(<ServiceRoot />);
    expect(await screen.findByText(/não está liberada para usar o serviço/)).toBeTruthy();
    expect(screen.getByText(/cli access grant/)).toBeTruthy();
    expect(screen.queryByText('Configurações')).toBeNull();
  });

  it('serviço parado ao abrir: oferece iniciar e entra quando ele atende', async () => {
    const account = vi.spyOn(api.backend, 'account').mockRejectedValue({ code: 'service.offline', message: '' });
    vi.spyOn(api.service, 'status').mockResolvedValue({ name: 'KyriosChronos', state: 'stopped', pid: null });
    const control = vi.spyOn(api.service, 'control').mockImplementation(async () => {
      account.mockResolvedValue({ name: 'LOJA\\ana', full: true, scopes: ['tasks:view'] });
      return { name: 'KyriosChronos', state: 'running', pid: 7 };
    });
    wrap(<ServiceRoot />);
    fireEvent.click(await screen.findByText('Iniciar'));
    expect(await screen.findByText('LOJA\\ana')).toBeTruthy();
    expect(control).toHaveBeenCalledWith('start');
  });

  it('serviço que para no meio: avisa sem fechar a tela', async () => {
    const account = vi.spyOn(api.backend, 'account').mockResolvedValue({ name: 'LOJA\\ana', full: true, scopes: ['tasks:view'] });
    wrap(<ServiceRoot />);
    await screen.findByText('LOJA\\ana');
    account.mockRejectedValue({ code: 'service.offline', message: '' });
    window.dispatchEvent(new CustomEvent(SERVICE_EVENT, { detail: false }));
    expect(await screen.findByText('O serviço não está atendendo')).toBeTruthy();
    expect(screen.getByText('LOJA\\ana')).toBeTruthy();
    account.mockResolvedValue({ name: 'LOJA\\ana', full: true, scopes: ['tasks:view'] });
    fireEvent.click(screen.getByText('Tentar de novo'));
    await waitFor(() => expect(screen.queryByText('O serviço não está atendendo')).toBeNull());
  });
});
