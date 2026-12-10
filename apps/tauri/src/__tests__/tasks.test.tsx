import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { TasksPage } from '../features/tasks/TasksPage';

describe('TasksPage (backend de prévia)', () => {
  afterEach(cleanup);
  it('lista, filtra e cria uma tarefa', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><TasksPage /></I18nProvider>);
    await screen.findByText('Backup MySQL diário');

    fireEvent.change(screen.getByLabelText('Buscar…'), { target: { value: 'relat' } });
    expect(screen.queryByText('Backup MySQL diário')).toBeNull();
    fireEvent.change(screen.getByLabelText('Buscar…'), { target: { value: '' } });

    fireEvent.click(screen.getByText('Nova Tarefa'));
    fireEvent.change(screen.getByLabelText('Nome'), { target: { value: 'Teste' } });
    fireEvent.change(screen.getByLabelText('Script ou executável'), { target: { value: 'C:\\x.bat' } });
    fireEvent.click(screen.getByText('Criar'));
    await waitFor(() => expect(screen.getByText('Teste')).toBeTruthy());
  });

  it('mostra o erro traduzido quando o backend recusa', async () => {
    render(<I18nProvider><TasksPage /></I18nProvider>);
    await screen.findByText('Backup MySQL diário');
    fireEvent.click(screen.getByText('Nova Tarefa'));
    fireEvent.click(screen.getByText('Criar'));
    expect(await screen.findByText('Preencha os campos obrigatórios.')).toBeTruthy();
  });
});
