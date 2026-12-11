import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { BackupsPage } from '../features/backups/BackupsPage';
import { missingTool } from '../features/backups/BackupFormModal';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><BackupsPage /></I18nProvider>);
  await screen.findAllByText('ERP produção');
};

describe('BackupsPage (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('editar sem digitar a senha mantém a salva (não manda o campo)', async () => {
    await setup();
    const spy = vi.spyOn(api.backups, 'update');
    fireEvent.click(screen.getAllByLabelText('Editar')[0]);
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getAllByLabelText('Senha')[0]).toHaveProperty('value', '');
    fireEvent.click(within(dialog).getByText('Salvar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    expect(spy.mock.calls[0][1].password).toBeUndefined();
  });

  it('“apagar senha salva” manda string vazia', async () => {
    await setup();
    const spy = vi.spyOn(api.backups, 'update');
    fireEvent.click(screen.getAllByLabelText('Editar')[0]);
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByLabelText('Apagar senha salva'));
    fireEvent.click(within(dialog).getByText('Salvar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    expect(spy.mock.calls[0][1].password).toBe('');
  });

  it('SQL Server sem bancos não salva', async () => {
    await setup();
    const spy = vi.spyOn(api.backups, 'create');
    fireEvent.click(screen.getByText('Novo Perfil'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Banco de dados'), { target: { value: 'sqlserver' } });
    fireEvent.click(within(dialog).getByText('Criar'));
    expect(await within(dialog).findByText('O SQL Server exige escolher os bancos.')).toBeTruthy();
    expect(spy).not.toHaveBeenCalled();
  });

  it('carrega bancos do servidor como lista de seleção', async () => {
    await setup();
    fireEvent.click(screen.getByText('Novo Perfil'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByText('Carregar bancos'));
    fireEvent.click(await within(dialog).findByLabelText('estoque'));
    expect(within(dialog).getByLabelText('estoque')).toHaveProperty('checked', true);
  });

  it('histórico mostra .bak remoto e o erro traduzido do envio', async () => {
    await setup();
    expect(screen.getByText('gravado no servidor', { exact: false })).toBeTruthy();
    expect(screen.getByText(/Usuário ou senha recusados pelo destino/)).toBeTruthy();
  });

  it('destino existente: senha mantida, chave fixada não é reenviada', async () => {
    await setup();
    const spy = vi.spyOn(api.backups, 'update');
    fireEvent.click(screen.getAllByLabelText('Editar')[0]);
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('SHA256:8diCqHalbGeoTKEe5LGvcB7b5X65KbEm1TKPsz5THa0')).toBeTruthy();
    fireEvent.click(within(dialog).getByText('Salvar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    const [tg] = spy.mock.calls[0][1].targets;
    expect(tg.id).toBe('t1');
    expect(tg.password).toBeUndefined();
    expect(tg.hostKey).toBeUndefined();
  });

  it('novo destino SFTP: testar mostra a chave e “fixar” a envia', async () => {
    await setup();
    const spy = vi.spyOn(api.backups, 'update');
    fireEvent.click(screen.getAllByLabelText('Editar')[1]);
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByText('Adicionar destino'));
    fireEvent.change(within(dialog).getByLabelText('Servidor', { selector: 'fieldset input' }), { target: { value: 'nas01' } });
    fireEvent.click(within(dialog).getByText('Testar destino'));
    fireEvent.click(await within(dialog).findByText('Fixar esta chave'));
    fireEvent.click(within(dialog).getByText('Salvar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    const [tg] = spy.mock.calls[0][1].targets;
    expect(tg).toMatchObject({ kind: 'sftp', host: 'nas01', password: '', hostKey: 'SHA256:8diCqHalbGeoTKEe5LGvcB7b5X65KbEm1TKPsz5THa0' });
    expect(tg.id).toBeUndefined();
  });
});

describe('missingTool', () => {
  const all = { mysqldump: 'x', sqlpackage: 'y', sevenZip: 'z' };
  it('aponta a ferramenta que falta para a combinação escolhida', () => {
    expect(missingTool({ engine: 'mysql', sqlserverFormat: 'bak', compression: 'none' }, { ...all, mysqldump: null })).toBe('mysqldump');
    expect(missingTool({ engine: 'sqlserver', sqlserverFormat: 'bak', compression: 'none' }, { ...all, sqlpackage: null })).toBeNull();
    expect(missingTool({ engine: 'sqlserver', sqlserverFormat: 'bacpac', compression: 'none' }, { ...all, sqlpackage: null })).toBe('SqlPackage');
    expect(missingTool({ engine: 'mysql', sqlserverFormat: 'bak', compression: '7z' }, { ...all, sevenZip: null })).toBe('7-Zip');
  });
});

describe('maybeKey', () => {
  it('traduz chave com parâmetros e deixa texto cru como está', async () => {
    const { maybeKey } = await import('../lib/format');
    const { ptBR } = await import('../i18n/pt-BR');
    const t = (k: string, v?: Record<string, string | number>) => {
      const text = k.split('.').reduce<unknown>((o, p) => (o as Record<string, unknown>)?.[p], ptBR);
      return typeof text === 'string' ? text.replace(/\{(\w+)\}/g, (_, x) => String(v?.[x] ?? `{${x}}`)) : k;
    };
    expect(maybeKey(t as never, 'upload.hostKeyChanged|SHA256:a|SHA256:b')).toMatch(/fixada SHA256:a, recebida SHA256:b/);
    expect(maybeKey(t as never, '530 Login incorrect.')).toBe('530 Login incorrect.');
    expect(maybeKey(t as never, 'nao.existe')).toBe('nao.existe');
  });
});
