import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import type { LogEntry } from '../api/types';
import { LogsPage, filterLogs } from '../features/logs/LogsPage';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><LogsPage /></I18nProvider>);
  await screen.findByText('execução concluída');
};

describe('LogsPage (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('abas separam logs, erros e auditoria', async () => {
    await setup();
    expect(screen.queryByText('dispositivo autorizado na rede')).toBeNull();
    fireEvent.click(screen.getByRole('tab', { name: 'Erros' }));
    await waitFor(() => expect(screen.queryByText('execução concluída')).toBeNull());
    expect(screen.getByText('backup falhou')).toBeTruthy();
    fireEvent.click(screen.getByRole('tab', { name: 'Auditoria' }));
    await screen.findByText('dispositivo autorizado na rede');
    expect(screen.getByText('actor=ana#1001')).toBeTruthy();
  });

  it('busca encontra pelos campos, não só pela mensagem', async () => {
    await setup();
    fireEvent.change(screen.getByPlaceholderText('Buscar na mensagem e nos campos…'), { target: { value: '1045' } });
    await screen.findByText('backup falhou');
    expect(screen.queryByText('execução concluída')).toBeNull();
  });

  it('exportar mostra onde o arquivo foi gravado', async () => {
    await setup();
    const exp = vi.spyOn(api.logs, 'export');
    fireEvent.click(screen.getByRole('button', { name: 'CSV' }));
    await screen.findByText(/Exportado para .*kyrios-app-.*\.csv/);
    expect(exp).toHaveBeenCalledWith('app', 'csv', 1);
  });

  it('período e nível filtram', () => {
    const now = Date.parse('2026-12-14T12:00:00Z');
    const e = (h: number, level: LogEntry['level']): LogEntry => ({ ts: new Date(now - h * 3_600_000).toISOString(), level, target: 'k', message: `m${h}`, source: 'gui', pid: 1 });
    const rows = [e(0.5, 'INFO'), e(5, 'ERROR'), e(30, 'INFO')];
    expect(filterLogs(rows, '', '', 1 / 24, now).map((r) => r.message)).toEqual(['m0.5']);
    expect(filterLogs(rows, '', 'ERROR', 7, now).map((r) => r.message)).toEqual(['m5']);
    expect(filterLogs(rows, '', '', 1, now)).toHaveLength(2);
  });
});
