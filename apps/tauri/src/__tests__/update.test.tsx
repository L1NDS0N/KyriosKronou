import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { UpdateCard } from '../features/settings/UpdateCard';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><UpdateCard /></I18nProvider>);
  await screen.findByText('Versão instalada: 2.0.0');
};

describe('atualização', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('procurar mostra a versão nova e as notas; instalar pede confirmação', async () => {
    await setup();
    fireEvent.click(screen.getByRole('button', { name: 'Procurar atualização' }));
    await screen.findByText('Correções no sincronismo.');
    const install = vi.spyOn(api.update, 'install');
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
    fireEvent.click(screen.getByRole('button', { name: 'Instalar 2.1.0' }));
    expect(confirm.mock.calls[0][0]).toContain('fecha durante a instalação');
    expect(install).not.toHaveBeenCalled();
    confirm.mockReturnValue(true);
    fireEvent.click(screen.getByRole('button', { name: 'Instalar 2.1.0' }));
    await waitFor(() => expect(install).toHaveBeenCalled());
  });

  it('com execução em andamento explica por que não instalou', async () => {
    await setup();
    vi.spyOn(api.update, 'check').mockResolvedValue({ status: 'available', current: '2.0.0', version: '2.1.0', notes: '', percent: 0, reason: '' });
    fireEvent.click(screen.getByRole('button', { name: 'Procurar atualização' }));
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    vi.spyOn(api.update, 'install').mockResolvedValue({ status: 'available', current: '2.0.0', version: '2.1.0', notes: '', percent: 0, reason: 'update.busy|2' });
    fireEvent.click(await screen.findByRole('button', { name: 'Instalar 2.1.0' }));
    await screen.findByText(/Há 2 execução\(ões\) em andamento/);
  });

  it('build sem chave pública diz que não aceita pacote nenhum', async () => {
    await setup();
    vi.spyOn(api.update, 'check').mockResolvedValue({ status: 'blocked', current: '2.0.0', version: '', notes: '', percent: 0, reason: 'update.notConfigured' });
    fireEvent.click(screen.getByRole('button', { name: 'Procurar atualização' }));
    await screen.findByText(/sem ela nenhum pacote é aceito/);
    expect(screen.queryByRole('button', { name: /Instalar/ })).toBeNull();
  });
});
