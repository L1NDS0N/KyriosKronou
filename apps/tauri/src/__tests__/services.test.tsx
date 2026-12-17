import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { ServicesPage } from '../features/services/ServicesPage';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><ServicesPage /></I18nProvider>);
  await screen.findByText('Nginx');
};

describe('ServicesPage (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('parar envia a operação e a lista reflete o novo estado', async () => {
    await setup();
    const apply = vi.spyOn(api.nssm, 'apply');
    fireEvent.click(screen.getByRole('button', { name: 'Parar' }));
    await waitFor(() => expect(apply).toHaveBeenCalledWith({ op: 'stop', name: 'nginx' }));
    await waitFor(() => expect(screen.getAllByRole('button', { name: 'Iniciar' })).toHaveLength(2));
  });

  it('remover pergunta antes e respeita o cancelar', async () => {
    await setup();
    vi.spyOn(window, 'confirm').mockReturnValue(false);
    const apply = vi.spyOn(api.nssm, 'apply');
    fireEvent.click(screen.getAllByRole('button', { name: 'Excluir' })[0]);
    expect(apply).not.toHaveBeenCalled();
  });

  it('novo serviço: argumentos vão como uma linha e o erro do backend sai traduzido', async () => {
    await setup();
    fireEvent.click(screen.getByRole('button', { name: 'Novo serviço' }));
    fireEvent.change(screen.getByLabelText('Nome do serviço'), { target: { value: 'KyriosChronos' } });
    fireEvent.change(screen.getByLabelText('Aplicativo'), { target: { value: 'C:\\app\\a.exe' } });
    fireEvent.change(screen.getByLabelText('Argumentos'), { target: { value: '--porta 80 "C:\\a b"' } });
    const apply = vi.spyOn(api.nssm, 'apply');
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    await screen.findByText('O serviço do Κύριος Χρόνος é controlado em Configurações, não aqui.');
    expect(apply.mock.calls[0][0]).toMatchObject({ op: 'install', params: { parameters: '--porta 80 "C:\\a b"' } });
  });

  it('sem NSSM mostra como instalar', async () => {
    vi.spyOn(api.nssm, 'status').mockResolvedValue({ installed: false, path: null, version: '' });
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><ServicesPage /></I18nProvider>);
    await screen.findByText('NSSM não encontrado');
  });
});
