import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { I18nProvider, translate, type MessageKey } from '../i18n';
import { TasksPage } from '../features/tasks/TasksPage';
import { BackupsPage } from '../features/backups/BackupsPage';
import { taskImportLines, transferErrorText } from '../features/transfer/messages';

const t = (k: MessageKey, v?: Record<string, string | number>) => translate('pt-BR', k, v);

describe('mensagens de importação', () => {
  it('motivo do arquivo vira texto próprio, o resto segue o código', () => {
    expect(transferErrorText(t, { code: 'error.validation', message: 'importFile' })).toBe('O arquivo não é uma exportação do Κύριος Χρόνος.');
    expect(transferErrorText(t, { code: 'error.io', message: 'x' })).toBe('Falha de leitura/gravação.');
  });

  it('importação recusada lista cada item', () => {
    const r = taskImportLines(t, { format: 'kyrios', imported: [], nssm: [], errors: [
      { index: 2, name: 'B', code: 'error.invalidCron', message: 'x' },
      { index: 4, name: '', code: 'error.validation', message: 'importItem' },
    ] });
    expect(r.ok).toBe(false);
    expect(r.lines).toEqual(['Nada foi importado: 2 item(ns) com problema.', 'Item 2 (B): Expressão cron inválida.', 'Item 4: formato não reconhecido']);
  });
});

describe('telas (backend de prévia)', () => {
  afterEach(cleanup);
  it('Tarefas importa e exporta', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><TasksPage /></I18nProvider>);
    await screen.findByText('Backup MySQL diário');
    fireEvent.click(screen.getByText('Importar'));
    expect(await screen.findByText('1 tarefa(s) importada(s), desativadas: revise e ative.')).toBeTruthy();
    expect(await screen.findByText('Relatório importado')).toBeTruthy();
    fireEvent.click(screen.getByText('Exportar'));
    expect(await screen.findByText(/exportado\(s\) para C:\\Users/)).toBeTruthy();
  });

  it('Backups exporta perfil sem senha e importa', async () => {
    render(<I18nProvider><BackupsPage /></I18nProvider>);
    await screen.findAllByText('ERP produção');
    fireEvent.click(screen.getAllByLabelText('Exportar perfil (sem senhas)')[0]);
    expect(await screen.findByText(/1 item\(ns\) exportado/)).toBeTruthy();
    fireEvent.click(screen.getByText('Importar perfil'));
    expect(await screen.findByText(/“ERP \(importado\)” importado e desativado/)).toBeTruthy();
  });
});
