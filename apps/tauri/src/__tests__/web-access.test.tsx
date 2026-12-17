import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { WebAccessCard } from '../features/settings/WebAccessCard';

describe('allowlist do painel web', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('liga o painel, adiciona conta com permissões e grava', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const save = vi.spyOn(api.webAccess, 'save');
    render(<I18nProvider><WebAccessCard /></I18nProvider>);
    fireEvent.click(await screen.findByRole('switch', { name: 'Ligar o painel web' }));
    fireEvent.click(screen.getByRole('button', { name: 'Adicionar conta' }));
    const logins = screen.getAllByLabelText('Login do GitHub');
    fireEvent.change(logins[logins.length - 1], { target: { value: 'carol' } });
    const scopes = screen.getAllByLabelText('Permissões');
    fireEvent.change(scopes[scopes.length - 1], { target: { value: 'tasks:view, logs' } });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    await waitFor(() => expect(save).toHaveBeenCalled());
    const sent = save.mock.lastCall![0];
    expect(sent.enabled).toBe(true);
    expect(sent.users.at(-1)).toEqual({ githubId: null, login: 'carol', scopes: ['tasks:view', 'logs'] });
    expect(await screen.findByText(/Salvo\./)).toBeTruthy();
  });

  it('porta privilegiada é recusada antes de chegar ao backend', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const save = vi.spyOn(api.webAccess, 'save');
    render(<I18nProvider><WebAccessCard /></I18nProvider>);
    fireEvent.change(await screen.findByLabelText('Porta'), { target: { value: '80' } });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    expect(await screen.findByText('Use uma porta entre 1024 e 65535.')).toBeTruthy();
    expect(save).not.toHaveBeenCalled();
  });
});
