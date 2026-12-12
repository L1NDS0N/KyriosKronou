import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { NetworkPage, formatUptime } from '../features/network/NetworkPage';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><NetworkPage /></I18nProvider>);
  await screen.findByText('Financeiro');
};

describe('NetworkPage (backend de prévia)', () => {
  afterEach(async () => { cleanup(); vi.restoreAllMocks(); await api.network.logout(); });

  it('sem login, autorizar fica bloqueado; o pedido nunca leva githubId', async () => {
    await setup();
    const add = screen.getByRole('button', { name: 'Autorizar dispositivo' });
    expect((add as HTMLButtonElement).disabled).toBe(true);

    const authorize = vi.spyOn(api.network, 'authorize');
    fireEvent.click(screen.getByRole('button', { name: 'Entrar com GitHub' }));
    expect((await screen.findByTestId('user-code')).textContent).toBe('ABCD-1234');
    await screen.findByText(/Conectado como @ana/, undefined, { timeout: 3000 });

    const id = 'AAAAAAA-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD';
    fireEvent.change(screen.getAllByLabelText('ID do dispositivo')[0], { target: { value: id.toLowerCase() } });
    fireEvent.change(screen.getAllByLabelText('Nome')[0], { target: { value: 'Servidor B' } });
    fireEvent.click(screen.getByRole('button', { name: 'Autorizar dispositivo' }));
    await screen.findByText('Servidor B');
    expect(authorize).toHaveBeenCalledWith(id.toLowerCase(), 'Servidor B');
  });

  it('erro do backend aparece traduzido, com o detalhe', async () => {
    await setup();
    fireEvent.click(screen.getByRole('button', { name: 'Nova pasta' }));
    fireEvent.change(screen.getByLabelText('Caminho da pasta'), { target: { value: 'relativo\\x' } });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    await (screen.findByText('O caminho precisa ser absoluto.'));

    vi.spyOn(api.network, 'saveFolder').mockRejectedValue({ code: 'error.network', message: 'network.deviceNotAuthorized|XYZ' });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    await (screen.findByText('A pasta não pode ser compartilhada com dispositivo não autorizado: XYZ'));
  });

  it('parar o daemon esconde as pastas e oferece iniciar', async () => {
    await setup();
    fireEvent.click(screen.getByRole('button', { name: 'Parar daemon' }));
    await screen.findByRole('button', { name: 'Iniciar daemon' });
    expect(screen.queryByText('Pastas compartilhadas')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Iniciar daemon' }));
    await screen.findByText('Financeiro');
  });

  it('tempo de atividade legível', () => {
    expect(formatUptime(59)).toBe('0m');
    expect(formatUptime(3 * 3600 + 120)).toBe('3h 2m');
    expect(formatUptime(93_784)).toBe('1d 2h 3m');
  });
});
