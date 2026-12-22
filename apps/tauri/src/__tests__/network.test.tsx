import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { I18nProvider, translate, type MessageKey } from '../i18n';
import { outcomeText } from '../features/network/FolderHooksSection';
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

  it('sem Syncthing, oferece instalar pelo Chocolatey (com confirmação)', async () => {
    const real = await api.network.status();
    vi.spyOn(api.network, 'status').mockResolvedValueOnce({ ...real, installed: false, running: false, reason: 'network.notInstalled' });
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    const install = vi.spyOn(api.network, 'install');
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><NetworkPage /></I18nProvider>);
    fireEvent.click(await screen.findByRole('button', { name: 'Instalar pelo Chocolatey' }));
    await screen.findByText('Financeiro');
    expect(install).toHaveBeenCalledWith();
  });

  it('cria e remove instância extra (cópia local)', async () => {
    await setup();
    await screen.findByText('HD Externo');
    fireEvent.change(screen.getByLabelText('Nome da instância'), { target: { value: 'Disco B' } });
    fireEvent.click(screen.getByRole('button', { name: 'Criar instância' }));
    await screen.findByText('Disco B');
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    const rows = screen.getAllByRole('row').filter((r) => r.textContent?.includes('Disco B'));
    fireEvent.click(within(rows[0]).getByRole('button', { name: 'Excluir' }));
    await waitFor(() => expect(screen.queryByText('Disco B')).toBeNull());

    fireEvent.change(screen.getByLabelText('Nome da instância'), { target: { value: '!!' } });
    fireEvent.click(screen.getByRole('button', { name: 'Criar instância' }));
    await screen.findByText('Dê um nome à instância (letras ou números).');
  });

  it('tarefa pós-sincronismo e compactação: container dentro da pasta é recusado', async () => {
    await setup();
    const row = screen.getAllByRole('row').find((r) => r.textContent?.includes('Financeiro'))!;
    fireEvent.click(within(row).getByRole('button', { name: 'Editar' }));
    await screen.findByLabelText('Tarefa depois do sincronismo');
    await screen.findAllByRole('option', { name: 'Backup MySQL diário' });
    fireEvent.change(screen.getByLabelText('Tarefa depois do sincronismo'), { target: { value: '1' } });
    fireEvent.change(screen.getByLabelText('Modo'), { target: { value: 'archive' } });
    expect(screen.getByText(/Compactar APAGA os originais/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText('Arquivo do container (.7z)'), { target: { value: 'D:\\Dados\\Financeiro\\c.7z' } });
    fireEvent.click(screen.getByRole('button', { name: 'Salvar' }));
    await screen.findByText('O container não pode ficar dentro da pasta compartilhada.');

    const saveHooks = vi.spyOn(api.network, 'saveFolderHooks');
    fireEvent.change(screen.getByLabelText('Arquivo do container (.7z)'), { target: { value: 'E:\\Arquivo\\fin.7z' } });
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    fireEvent.click(screen.getByRole('button', { name: 'Compactar agora' }));
    await screen.findByText('Compactação: 12 novo(s), 0 atualizado(s).');
    expect(saveHooks).toHaveBeenCalledWith('docs-fin', expect.objectContaining({ postTaskId: '1', compression: expect.objectContaining({ mode: 'archive', archivePath: 'E:\\Arquivo\\fin.7z' }) }));
  });

  it('leitura dos gatilhos falhou: salvar a pasta não apaga os gatilhos existentes', async () => {
    vi.spyOn(api.network, 'folderHooks').mockRejectedValue({ code: 'error.network', message: 'network.notRunning' });
    const saveHooks = vi.spyOn(api.network, 'saveFolderHooks');
    const saveFolder = vi.spyOn(api.network, 'saveFolder');
    await setup();
    const row = screen.getAllByRole('row').find((r) => r.textContent?.includes('Financeiro'))!;
    fireEvent.click(within(row).getByRole('button', { name: 'Editar' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Salvar' }));
    await waitFor(() => expect(saveFolder).toHaveBeenCalled());
    expect(screen.queryByLabelText('Tarefa depois do sincronismo')).toBeNull();
    expect(saveHooks).not.toHaveBeenCalled();
  });

  it('pasta pausada pelo pré-sincronismo pode ser retomada', async () => {
    const folders = await api.network.folders();
    vi.spyOn(api.network, 'folders').mockResolvedValue(folders.map((f) => (f.folder.id === 'fotos' ? { ...f, folder: { ...f.folder, paused: true } } : f)));
    const resume = vi.spyOn(api.network, 'resumeFolder');
    await setup();
    await screen.findByText('Pausada');
    fireEvent.click(screen.getByRole('button', { name: 'Retomar' }));
    await waitFor(() => expect(resume).toHaveBeenCalledWith('fotos'));
  });

  it('resultado da compactação traduzido pelo código', () => {
    const t = (k: string, v?: Record<string, string | number>) => translate('pt-BR', k as MessageKey, v);
    const base = { mode: 'archive' as const, file: null, added: 0, updated: 0, kept: 0, bytesBefore: 0, bytesAfter: 0 };
    expect(outcomeText(t, { ...base, ok: false, reason: 'network.compression.sevenZipMissing', detail: '' })).toBe('7-Zip não encontrado nesta máquina.');
    expect(outcomeText(t, { ...base, ok: false, reason: 'network.compression.failed', detail: 'disco cheio' })).toBe('A compactação falhou: disco cheio');
    expect(outcomeText(t, { ...base, ok: true, reason: null, detail: null, added: 3 }, true)).toBe('Restaurado: 3 arquivo(s).');
    expect(outcomeText(t, { ...base, ok: true, reason: null, detail: null, added: 1, kept: 2 }, true)).toContain('Outros 2');
  });

  it('tempo de atividade legível', () => {
    expect(formatUptime(59)).toBe('0m');
    expect(formatUptime(3 * 3600 + 120)).toBe('3h 2m');
    expect(formatUptime(93_784)).toBe('1d 2h 3m');
  });
});
