import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { ToolsCard } from '../features/settings/ToolsCard';
import { installRendererErrorLog } from '../lib/rendererErrors';

describe('caminhos das ferramentas de backup', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('mostra o que está em uso, salva e traduz o caminho recusado', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><ToolsCard /></I18nProvider>);
    await screen.findByText(/Em uso: C:\\Program Files\\7-Zip\\7z.exe/);
    expect(screen.getByText('Não encontrado')).toBeTruthy();
    const input = screen.getByLabelText('mysqldump');
    fireEvent.change(input, { target: { value: 'C:\\Windows\\calc.exe' } });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar caminhos' }));
    expect((await screen.findByRole('alert')).textContent).toContain('Caminho recusado para mysqldump');
    fireEvent.change(input, { target: { value: 'D:\\mariadb\\bin\\mysqldump.exe' } });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar caminhos' }));
    await screen.findByText('Caminhos salvos.');
    await screen.findByText('Em uso: D:\\mariadb\\bin\\mysqldump.exe');
  });
});

describe('erro não tratado na janela', () => {
  afterEach(() => vi.restoreAllMocks());

  it('vai para o log, com limite para não inundar', () => {
    const log = vi.spyOn(api.logs, 'rendererError').mockResolvedValue(undefined);
    const target = new EventTarget() as unknown as Window;
    const off = installRendererErrorLog(target);
    const boom = new Error('quebrou');
    target.dispatchEvent(Object.assign(new Event('error'), { message: 'quebrou', error: boom, filename: 'app.js', lineno: 3, colno: 7 }));
    expect(log).toHaveBeenCalledWith('quebrou', boom.stack, 'app.js:3:7');
    const rej = Object.assign(new Event('unhandledrejection'), { reason: 'sem catch' });
    for (let i = 0; i < 30; i++) target.dispatchEvent(rej);
    expect(log).toHaveBeenCalledTimes(20);
    off();
    target.dispatchEvent(rej);
    expect(log).toHaveBeenCalledTimes(20);
  });
});
