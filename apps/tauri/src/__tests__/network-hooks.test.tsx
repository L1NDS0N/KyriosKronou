import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { FolderModal } from '../features/network/FolderModal';

describe('tarefas pré/pós-sincronismo da pasta da rede', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('grava os vínculos à parte da pasta do Syncthing, com o bloqueio só quando há pré', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    await api.network.start();
    const view = (await api.network.folders())[0];
    const [task] = await api.tasks.list();
    const saveFolder = vi.spyOn(api.network, 'saveFolder');
    const saveHooks = vi.spyOn(api.network, 'saveHooks');
    render(<I18nProvider><FolderModal view={view} selfId="" devices={[]} onClose={() => undefined} onSaved={() => undefined} /></I18nProvider>);
    const pre = await screen.findByLabelText('Antes de sincronizar');
    await waitFor(() => expect(pre.querySelectorAll('option').length).toBeGreaterThan(1));
    expect(screen.queryByText('Se a tarefa de antes falhar, pausar a pasta')).toBeNull();
    fireEvent.change(pre, { target: { value: task.id } });
    fireEvent.click(await screen.findByText('Se a tarefa de antes falhar, pausar a pasta'));
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    await waitFor(() => expect(saveHooks).toHaveBeenCalledWith({ folderId: view.folder.id, preTaskId: task.id, postTaskId: null, preBlocks: true }));
    // O Syncthing descarta campo desconhecido: nada de gatilho no payload da pasta.
    expect(JSON.stringify(saveFolder.mock.lastCall![0])).not.toMatch(/PreSync|preTaskId|PostSync/);
  });
});
