import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { RetentionPage } from '../features/retention/RetentionPage';
import { NEW_POLICY, toPolicy } from '../features/retention/RetentionFormModal';
import { errorText } from '../lib/format';
import { translate, type MessageKey } from '../i18n';

const setup = async () => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  render(<I18nProvider><RetentionPage /></I18nProvider>);
  await screen.findAllByText('Dumps do ERP');
};

describe('RetentionPage (backend de prévia)', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('aplicar agora mostra a conta da prévia e não executa se a pessoa cancelar', async () => {
    await setup();
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
    const run = vi.spyOn(api.retention, 'runNow');
    fireEvent.click(screen.getByText('Aplicar agora'));
    await waitFor(() => expect(confirm).toHaveBeenCalled());
    expect(confirm.mock.calls[0][0]).toContain('vai apagar 2 arquivos (2.0 GB)');
    expect(run).not.toHaveBeenCalled();
  });

  it('confirmando, executa', async () => {
    await setup();
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    const run = vi.spyOn(api.retention, 'runNow');
    fireEvent.click(screen.getByText('Aplicar agora'));
    await waitFor(() => expect(run).toHaveBeenCalledWith('rt1'));
  });

  it('prévia no formulário lista os arquivos com o motivo traduzido', async () => {
    await setup();
    fireEvent.click(screen.getByText('Nova Retenção'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Pasta'), { target: { value: 'D:\\Bk' } });
    fireEvent.click(within(dialog).getByText('Pré-visualizar'));
    expect(await within(dialog).findByText(/2 de 40 arquivos seriam apagados/)).toBeTruthy();
    expect(within(dialog).getAllByText(/idade \(92d\)/).length).toBe(1);
  });

  it('analisar aplica a sugestão sem trocar formatos nem fonte da data', async () => {
    await setup();
    const spy = vi.spyOn(api.retention, 'create');
    fireEvent.click(screen.getByText('Nova Retenção'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Nome'), { target: { value: 'X' } });
    fireEvent.change(within(dialog).getByLabelText('Pasta'), { target: { value: 'D:\\Bk' } });
    fireEvent.change(within(dialog).getByLabelText('Formatos'), { target: { value: '.bak, .zip' } });
    fireEvent.click(within(dialog).getByText('Analisar pasta'));
    await within(dialog).findByText(/Sugestão aplicada/);
    fireEvent.click(within(dialog).getByText('Criar'));
    await waitFor(() => expect(spy).toHaveBeenCalled());
    const p = spy.mock.calls[0][0].policy;
    expect([p.keepDays, p.byCount, p.keepCount, p.dateSource]).toEqual([7, true, 11, 'metadata']);
    expect(p.extensions).toEqual(['.bak', '.zip']);
  });

  it('erro de validação do backend sai traduzido', async () => {
    await setup();
    fireEvent.click(screen.getByText('Nova Retenção'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.change(within(dialog).getByLabelText('Nome'), { target: { value: 'X' } });
    fireEvent.change(within(dialog).getByLabelText('Pasta'), { target: { value: 'relativa' } });
    fireEvent.click(within(dialog).getByText('Criar'));
    expect(await within(dialog).findByText('Use um caminho completo (ex.: D:\\Backups).')).toBeTruthy();
  });
});

describe('retenção: formatos e erros', () => {
  const t = (k: MessageKey, v?: Record<string, string | number>) => translate('pt-BR', k, v);

  it('campo de formatos vazio volta ao padrão; "todos" vira lista vazia', () => {
    const f = { name: '', description: '', folderPath: '', cronExpression: '', enabled: true };
    expect(toPolicy({ ...f, policy: NEW_POLICY, extText: '  ' }).extensions).toBeNull();
    expect(toPolicy({ ...f, policy: { ...NEW_POLICY, extensions: [] }, extText: '.zip' }).extensions).toEqual([]);
    expect(toPolicy({ ...f, policy: NEW_POLICY, extText: '.7z;.rar  .zip' }).extensions).toEqual(['.7z', '.rar', '.zip']);
  });

  it('códigos do backend com parâmetro são traduzidos', () => {
    expect(errorText(t, { code: 'error.retention', message: 'retention.field|keepDays' })).toBe('Valor inválido em keepDays.');
    expect(errorText(t, { code: 'error.retention', message: 'retention.pattern.noCapture' })).toBe('O padrão precisa capturar ano, mês e dia.');
  });
});
