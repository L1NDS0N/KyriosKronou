import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { webRoute } from '../api/web';
import { visibleRoutes } from '../app/routes';
import { MemoryPage, parseExcluded } from '../features/memory/MemoryPage';
import type { MemoryStatus } from '../api/types';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><MemoryPage /></I18nProvider>);
  await screen.findByText('Configuração');
};

describe('MemoryPage (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('mostra o histórico com gatilho, antes/depois e erro traduzido', async () => {
    await setup();
    expect(await screen.findByText('Por consumo', { selector: 'td *, td' })).toBeTruthy();
    expect(screen.getByText(/O Windows recusou descartar a lista standby \(0xC0000022\)/)).toBeTruthy();
    expect(screen.getAllByText(/142 processos limpos/).length).toBe(1);
  });

  it('salva o modo por consumo com a lista de exclusão normalizada', async () => {
    await setup();
    const save = vi.spyOn(api.memory, 'save');
    fireEvent.change(screen.getByLabelText('Limite de uso (%)'), { target: { value: '90' } });
    fireEvent.change(screen.getByLabelText('Processos excluídos'), { target: { value: 'sqlservr.exe\nChrome, chrome.exe\n\n' } });
    fireEvent.click(screen.getByText('Salvar'));
    await waitFor(() => expect(save).toHaveBeenCalled());
    const cfg = save.mock.calls[0][0];
    expect([cfg.trigger, cfg.thresholdPercent]).toEqual(['usage', 90]);
    expect(await screen.findByText('Configuração salva.')).toBeTruthy();
    // O backend tira o repetido (chrome = Chrome).
    expect((screen.getByLabelText('Processos excluídos') as HTMLTextAreaElement).value).toBe('sqlservr.exe\nChrome');
  });

  it('limite fora da faixa vem traduzido pelo código', async () => {
    await setup();
    fireEvent.change(screen.getByLabelText('Limite de uso (%)'), { target: { value: '30' } });
    fireEvent.click(screen.getByText('Salvar'));
    expect(await screen.findByText('O limite de uso deve ficar entre 50% e 99%.')).toBeTruthy();
  });

  it('por tempo troca os campos de consumo pelo editor de cron', async () => {
    await setup();
    fireEvent.change(screen.getByLabelText('Gatilho'), { target: { value: 'schedule' } });
    expect(screen.queryByLabelText('Limite de uso (%)')).toBeNull();
    expect(screen.getByDisplayValue('0 3 * * *')).toBeTruthy();
  });

  it('limpar agora só pede ao serviço', async () => {
    await setup();
    const req = vi.spyOn(api.memory, 'requestRun');
    fireEvent.click(screen.getByText('Limpar agora'));
    await waitFor(() => expect(req).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/Pedido enviado ao serviço/)).toBeTruthy();
  });

  it('sem o serviço avisa que a limpeza não roda pela janela', async () => {
    const real = api.memory.status;
    vi.spyOn(api.memory, 'status').mockImplementation(async () => ({ ...(await real()), serviceActive: false } satisfies MemoryStatus));
    await setup();
    expect(await screen.findByText(/não está rodando/)).toBeTruthy();
  });
});

describe('limpeza de RAM: rotas e menu', () => {
  it('lista de exclusão aceita linha, vírgula e ponto e vírgula', () => {
    expect(parseExcluded(' a.exe ;b\n\nc, ')).toEqual(['a.exe', 'b', 'c']);
  });

  it('na web cada comando vai para a rota com escopo próprio', () => {
    expect(webRoute('memory_status')).toEqual({ method: 'GET', path: '/api/memory/status' });
    expect(webRoute('request_memory_cleanup')?.method).toBe('POST');
    expect(webRoute('save_memory_config', { config: { enabled: true } })).toEqual({ method: 'PUT', path: '/api/memory/config', body: { enabled: true } });
    expect(visibleRoutes(true, ['tasks:view']).some((r) => r.id === 'memory')).toBe(false);
    expect(visibleRoutes(true, ['memory:view']).some((r) => r.id === 'memory')).toBe(true);
    expect(visibleRoutes(false).some((r) => r.id === 'memory')).toBe(true);
  });
});
