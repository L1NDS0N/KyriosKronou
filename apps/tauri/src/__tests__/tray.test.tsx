import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { App } from '../App';
import { SettingsPage } from '../features/settings/SettingsPage';

describe('bandeja e preferências da janela', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('o menu da bandeja recebe os textos no idioma da janela e é reenviado ao trocar', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const labels = vi.spyOn(api.tray, 'setLabels');
    render(<I18nProvider><App /></I18nProvider>);
    await waitFor(() => expect(labels).toHaveBeenCalled());
    expect(labels.mock.lastCall![0]).toMatchObject({ quit: 'Sair', runBackup: 'Executar backup', network: 'Rede', tooltip: 'Κύριος Χρόνος' });
    fireEvent.click(screen.getByRole('button', { name: 'EN' }));
    await waitFor(() => expect(labels.mock.lastCall![0]).toMatchObject({ quit: 'Quit', network: 'Network' }));
  });

  it('Configurações grava fechar-para-bandeja e iniciar com o Windows', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const setPrefs = vi.spyOn(api.window, 'setPrefs');
    render(<I18nProvider><SettingsPage /></I18nProvider>);
    const autostart = await screen.findByRole('switch', { name: 'Iniciar com o Windows' });
    fireEvent.click(autostart);
    await waitFor(() => expect(setPrefs).toHaveBeenCalledWith({ closeToTray: true, autostart: true }));
    await waitFor(() => expect((screen.getByRole('switch', { name: 'Iniciar com o Windows' }) as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByRole('switch', { name: 'Fechar para a bandeja' }));
    await waitFor(() => expect(setPrefs).toHaveBeenLastCalledWith({ closeToTray: false, autostart: true }));
  });
});
