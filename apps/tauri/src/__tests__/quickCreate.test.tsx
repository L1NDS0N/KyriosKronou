import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { autoCorrectCron, parseQuickText, splitArgs } from '../features/tasks/quickCreate';
import { QuickCreateModal } from '../features/tasks/QuickCreateModal';
import { CronField } from '../features/tasks/CronField';
import { api } from '../api/client';

describe('criação rápida: texto', () => {
  it('corrige atalhos de cron como o Electron', () => {
    expect(autoCorrectCron('daily')).toBe('0 0 * * *');
    expect(autoCorrectCron('02:30')).toBe('30 2 * * *');
    expect(autoCorrectCron('15')).toBe('15 * * * *');
    expect(autoCorrectCron('0  9 * ')).toBe('0 9 * * *');
  });

  it('argumentos com aspas preservam espaços', () => {
    expect(splitArgs('-Full "D:\\Meus Dumps" -x')).toEqual(['-Full', 'D:\\Meus Dumps', '-x']);
    expect(splitArgs('""')).toEqual(['']);
    expect(splitArgs('"aberta')).toBeNull();
  });

  it('valida cada linha', () => {
    const lines = parseQuickText('0 2 * * * | A | C:\\a.ps1 | -x | desc\n\nso | dois\nx | B | C:\\b.py\nx | | C:\\c.bat\nx | C | C:\\c.cmd | "aberta');
    expect(lines.map((l) => l.error?.key ?? 'ok')).toEqual(['ok', 'minFields', 'ext', 'noName', 'quote']);
    expect(lines[0]).toMatchObject({ lineNum: 1, cron: '0 2 * * *', name: 'A', args: ['-x'], description: 'desc' });
  });
});

describe('QuickCreateModal (backend de prévia)', () => {
  afterEach(cleanup);
  it('mostra a prévia, avisa colisão com o lote e cria só as válidas', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const create = vi.spyOn(api.tasks, 'create');
    const onCreated = vi.fn();
    render(<I18nProvider><QuickCreateModal onClose={() => {}} onCreated={onCreated} /></I18nProvider>);
    fireEvent.change(screen.getByLabelText('Uma tarefa por linha'), {
      target: { value: '0 5 * * * | Primeira | C:\\a.bat\n*/30 5 * * * | Segunda | C:\\b.bat\nx | Ruim | C:\\c.py' },
    });
    await screen.findByText(/2 válidas/, undefined, { timeout: 3000 });
    expect(screen.getByText(/1 com problema/)).toBeTruthy();
    expect(await screen.findByText(/colide com .*Primeira \(nesta lista\)/, undefined, { timeout: 3000 })).toBeTruthy();
    fireEvent.click(screen.getByText('Criar 2'));
    await waitFor(() => expect(onCreated).toHaveBeenCalled());
    expect(create).toHaveBeenCalledTimes(2);
    create.mockRestore();
  });
});

describe('CronField: aviso de conflito', () => {
  afterEach(cleanup);
  it('lista quem dispara no mesmo minuto e aplica a sugestão', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const onChange = vi.fn();
    render(<I18nProvider><CronField value="0 3 * * *" onChange={onChange} /></I18nProvider>);
    expect(await screen.findByText('2 itens agendados disparam no mesmo minuto', undefined, { timeout: 3000 })).toBeTruthy();
    expect(screen.getByText('Backup MySQL diário')).toBeTruthy();
    fireEvent.click(screen.getByText('Usar 1 3 * * *'));
    expect(onChange).toHaveBeenCalledWith('1 3 * * *');
  });

  it('o item em edição não colide consigo mesmo', async () => {
    render(<I18nProvider><CronField value="30 3 * * 2" onChange={() => {}} exclude={{ kind: 'task', id: '2' }} /></I18nProvider>);
    expect(await screen.findByText(/Nenhum outro item agendado/, undefined, { timeout: 3000 })).toBeTruthy();
  });
});
