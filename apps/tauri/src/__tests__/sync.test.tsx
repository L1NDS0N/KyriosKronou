import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { SyncPage } from '../features/sync/SyncPage';
import { toForm, toInput } from '../features/sync/SyncFormModal';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><SyncPage /></I18nProvider>);
  await screen.findAllByText('Documentos → NAS');
};

describe('SyncPage (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('com espelho, sincronizar mostra quantos arquivos serão apagados e respeita o cancelar', async () => {
    await setup();
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
    const run = vi.spyOn(api.sync, 'runNow');
    fireEvent.click(screen.getAllByText('Sincronizar agora')[1]);
    await waitFor(() => expect(confirm).toHaveBeenCalled());
    expect(confirm.mock.calls[0][0]).toContain('vai apagar 1 arquivos');
    expect(run).not.toHaveBeenCalled();
  });

  it('sem nada a apagar, sincroniza sem perguntar', async () => {
    await setup();
    const confirm = vi.spyOn(window, 'confirm');
    const run = vi.spyOn(api.sync, 'runNow');
    const ids = (await api.sync.list()).map((p) => p.id);
    // Perfil com limpeza ligada, mas a prévia não condena nada: só copia.
    vi.spyOn(api.sync, 'preview').mockResolvedValue({ plan: { copy: [], delete: [], skipped: 0, totalSource: 0, totalBytes: 0, copyBytes: 0, unreadable: [] }, retention: [], retentionBytes: 0 });
    fireEvent.click(screen.getAllByText('Sincronizar agora')[0]);
    await waitFor(() => expect(run).toHaveBeenCalledWith(ids[0]));
    expect(confirm).not.toHaveBeenCalled();
  });

  it('simular abre a lista do que será copiado e apagado', async () => {
    await setup();
    fireEvent.click(screen.getAllByText('Simular')[1]);
    const dialog = await screen.findByRole('dialog');
    expect(await within(dialog).findByText(/2 arquivos a copiar/)).toBeTruthy();
    expect(within(dialog).getByText('contratos/2025/acordo.pdf')).toBeTruthy();
    expect(within(dialog).getByText('contratos/restrito')).toBeTruthy();
    expect(within(dialog).getByText(/1 arquivos seriam apagados no destino pelo espelho/)).toBeTruthy();
  });

  it('destino FTP sem servidor: erro traduzido do backend', async () => {
    await setup();
    fireEvent.click(screen.getByText('Novo Sincronismo'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Nome'), { target: { value: 'X' } });
    fireEvent.change(within(dialog).getByLabelText('Pasta de origem'), { target: { value: 'D:\\Dados' } });
    fireEvent.change(within(dialog).getByLabelText('Tipo de destino'), { target: { value: 'ftp' } });
    fireEvent.click(within(dialog).getByText('Criar'));
    expect(await within(dialog).findByText('Informe o servidor.')).toBeTruthy();
  });

  it('testar SFTP mostra a chave e “fixar” a envia ao salvar', async () => {
    await setup();
    const spy = vi.spyOn(api.sync, 'create');
    fireEvent.click(screen.getByText('Novo Sincronismo'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Nome'), { target: { value: 'X' } });
    fireEvent.change(within(dialog).getByLabelText('Pasta de origem'), { target: { value: 'D:\\Dados' } });
    fireEvent.change(within(dialog).getByLabelText('Tipo de destino'), { target: { value: 'sftp' } });
    fireEvent.change(within(dialog).getByLabelText('Servidor'), { target: { value: 'nas' } });
    fireEvent.click(within(dialog).getByText('Testar destino'));
    fireEvent.click(await within(dialog).findByText('Fixar esta chave'));
    fireEvent.click(within(dialog).getByText('Criar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    expect(spy.mock.calls[0][0].dest.hostKey).toMatch(/^SHA256:/);
  });
});

describe('vigiar a pasta', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('ligar o vigia envia a espera em milissegundos e a lista mostra o perfil vigiado', async () => {
    await setup();
    expect(screen.getByText('vigiando a pasta')).toBeTruthy();
    const spy = vi.spyOn(api.sync, 'create');
    fireEvent.click(screen.getByText('Novo Sincronismo'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Nome'), { target: { value: 'X' } });
    fireEvent.change(within(dialog).getByLabelText('Pasta de origem'), { target: { value: 'D:\\Dados' } });
    fireEvent.click(within(dialog).getByLabelText('Vigiar a pasta de origem'));
    fireEvent.change(within(dialog).getByLabelText('Esperar sem mudanças (s)'), { target: { value: '5' } });
    fireEvent.click(within(dialog).getByText('Criar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    expect([spy.mock.calls[0][0].watchEnabled, spy.mock.calls[0][0].watchDebounceMs]).toEqual([true, 5000]);
  });
});

describe('formulário de sincronismo', () => {
  it('senha só-escrita, exclusões por linha e formatos da limpeza', async () => {
    const [p] = await api.sync.list();
    const f = toForm(p);
    expect(f.password).toBe('');
    expect(toInput(f, true).password).toBeUndefined();
    expect(toInput({ ...f, clearPassword: true }, true).password).toBe('');
    expect(toInput({ ...f, excludesText: ' *.log \n\n node_modules ' }, true).excludes).toEqual(['*.log', 'node_modules']);
    expect(toInput({ ...f, extText: '' }, true).retention.extensions).toBeNull();
    expect(toInput(toForm(), false).password).toBe('');
  });
});
