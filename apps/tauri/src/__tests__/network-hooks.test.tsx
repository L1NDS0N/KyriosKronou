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
    await waitFor(() => expect(saveHooks).toHaveBeenCalledWith(expect.objectContaining({ folderId: view.folder.id, preTaskId: task.id, postTaskId: null, preBlocks: true })));
    // O Syncthing descarta campo desconhecido: nada de gatilho no payload da pasta.
    expect(JSON.stringify(saveFolder.mock.lastCall![0])).not.toMatch(/PreSync|preTaskId|PostSync|ompression/);
  });

  it('compactação em container: grava a política, compacta agora e avisa que o container só cresce', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    await api.network.start();
    const view = (await api.network.folders())[0];
    const saveHooks = vi.spyOn(api.network, 'saveHooks');
    const compress = vi.spyOn(api.network, 'compressNow');
    render(<I18nProvider><FolderModal view={view} selfId="" devices={[]} onClose={() => undefined} onSaved={() => undefined} /></I18nProvider>);
    fireEvent.change(await screen.findByLabelText('Modo'), { target: { value: 'archive' } });
    fireEvent.change(screen.getByLabelText('Arquivo do container'), { target: { value: 'E:\\Arquivo\\fin.7z' } });
    fireEvent.change(screen.getByLabelText('Só estas extensões'), { target: { value: '.log\n\n.bak ' } });
    expect(screen.getByText(/O container só cresce/)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Compactar agora' }));
    await waitFor(() => expect(document.querySelector('.callout')?.textContent).toBe('Compactados: 3 novos, 0 atualizados.'));
    expect(compress).toHaveBeenCalledWith(view.folder.id);
    expect(saveHooks.mock.calls[0][0].compression).toMatchObject({ mode: 'archive', archivePath: 'E:\\Arquivo\\fin.7z', extensions: ['.log', '.bak'] });
  });
});

describe('leitura dos gatilhos falhou', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });
  it('salvar a pasta não apaga os gatilhos existentes', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    await api.network.start();
    const view = (await api.network.folders())[0];
    vi.spyOn(api.network, 'hooks').mockRejectedValue({ code: 'error.network', message: 'network.notRunning' });
    const saveHooks = vi.spyOn(api.network, 'saveHooks');
    const saveFolder = vi.spyOn(api.network, 'saveFolder');
    render(<I18nProvider><FolderModal view={view} selfId="" devices={[]} onClose={() => undefined} onSaved={() => undefined} /></I18nProvider>);
    fireEvent.click(await screen.findByRole('button', { name: 'Salvar' }));
    await waitFor(() => expect(saveFolder).toHaveBeenCalled());
    expect(screen.queryByLabelText('Antes de sincronizar')).toBeNull();
    expect(saveHooks).not.toHaveBeenCalled();
  });
});
