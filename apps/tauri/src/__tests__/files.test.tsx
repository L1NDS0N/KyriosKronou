import { useState, type ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { PathInput } from '../components/ui';
import { RunStatusBar } from '../features/runs/RunStatusBar';
import { resetRunsStore } from '../features/runs/store';
import { BackupsPage, fileName } from '../features/backups/BackupsPage';
import { TasksPage } from '../features/tasks/TasksPage';
import { scriptName } from '../features/tasks/ScriptEditorModal';
import { useExternalLinks } from '../hooks/useExternalLinks';

const wrap = (ui: ReactNode) => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  return render(<I18nProvider>{ui}</I18nProvider>);
};

afterEach(() => { cleanup(); vi.restoreAllMocks(); resetRunsStore(); });

describe('execuções ao vivo', () => {
  it('a barra conta o que o serviço executa e abre o visualizador com passos e saída', async () => {
    wrap(<RunStatusBar />);
    const bar = await screen.findByText('1 execução em andamento');
    fireEvent.click(bar);
    const dialog = await screen.findByRole('dialog');
    expect(await within(dialog).findByText('ERP produção')).toBeTruthy();
    expect(within(dialog).getByText(/executada pelo serviço/)).toBeTruthy();
    expect(within(dialog).getAllByText('Banco erp').length).toBeGreaterThan(0);
    expect(within(dialog).getByRole('progressbar')).toBeTruthy();
  });

  it('o visualizador pede só as linhas novas', async () => {
    const spy = vi.spyOn(api.runs, 'detail');
    wrap(<RunStatusBar />);
    fireEvent.click(await screen.findByText('1 execução em andamento'));
    await waitFor(() => expect(spy.mock.calls.length).toBeGreaterThan(1), { timeout: 3000 });
    const [, first] = spy.mock.calls[0];
    expect(first).toBe(0);
    expect(spy.mock.calls.slice(1).every(([id]) => id === 'live1')).toBe(true);
  });

  it('o selo aparece na linha do perfil que está rodando', async () => {
    wrap(<BackupsPage />);
    expect(await screen.findByText(/Executando \d+%/)).toBeTruthy();
  });
});

function PathHarness(props: { kind?: 'file' | 'directory'; mustExist?: boolean; initial?: string }) {
  const [v, setV] = useState(props.initial ?? '');
  return <><label htmlFor="p">Caminho</label><PathInput id="p" kind={props.kind} mustExist={props.mustExist} value={v} onChange={setV} /><output>{v}</output></>;
}

describe('campo de caminho', () => {
  it('completa pelo disco e escolhe com o teclado', async () => {
    wrap(<PathHarness kind="file" />);
    const input = screen.getByLabelText('Caminho');
    fireEvent.change(input, { target: { value: 'C:\\Scripts\\b' } });
    expect(await screen.findByText('backup-mysql.ps1')).toBeTruthy();
    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(document.querySelector('output')?.textContent).toBe('C:\\Scripts\\backup-mysql.ps1');
  });

  it('pasta pede só pastas e avisa o caminho inexistente ao sair do campo', async () => {
    wrap(<PathHarness kind="directory" initial="" />);
    const input = screen.getByLabelText('Caminho');
    fireEvent.change(input, { target: { value: 'C:\\Scripts\\' } });
    expect(await screen.findByText('antigos')).toBeTruthy();
    expect(screen.queryByText('backup-mysql.ps1')).toBeNull();
    fireEvent.change(input, { target: { value: 'sem-unidade' } });
    fireEvent.blur(input);
    expect(await screen.findByText('Este caminho não existe.')).toBeTruthy();
  });

  it('caminho que o app cria não é marcado como erro', async () => {
    wrap(<PathHarness kind="directory" mustExist={false} />);
    const input = screen.getByLabelText('Caminho');
    fireEvent.change(input, { target: { value: 'nova-pasta' } });
    fireEvent.blur(input);
    await new Promise((r) => setTimeout(r, 400));
    expect(screen.queryByText('Este caminho não existe.')).toBeNull();
  });
});

describe('arquivos de backup', () => {
  it('mostrar no Explorer manda o perfil e só o NOME do arquivo', async () => {
    const spy = vi.spyOn(api.files, 'revealBackup');
    wrap(<BackupsPage />);
    const buttons = await screen.findAllByLabelText('Mostrar no Explorer');
    fireEvent.click(buttons[0]);
    await waitFor(() => expect(spy).toHaveBeenCalled());
    const [profileId, name] = spy.mock.calls[0];
    expect(profileId).toBe('b1');
    expect(name).not.toMatch(/[\\/]/);
    expect(fileName('D:\\Backups\\erp.sql.zip')).toBe('erp.sql.zip');
  });

  it('estatísticas do histórico no cabeçalho', async () => {
    wrap(<BackupsPage />);
    expect(await screen.findByText(/execuções · \d+ com sucesso · \d+ com falha/)).toBeTruthy();
  });
});

describe('editor de script', () => {
  it('abre o script da tarefa, salva na pasta de scripts e a tarefa passa a apontar para lá', async () => {
    const save = vi.spyOn(api.files, 'saveScript');
    wrap(<TasksPage />);
    fireEvent.click((await screen.findAllByLabelText('Editar'))[0]);
    const task = await screen.findByRole('dialog');
    fireEvent.click(within(task).getByText('Editor'));
    const editor = await screen.findByLabelText('Conteúdo do script');
    await waitFor(() => expect((editor as HTMLTextAreaElement).value).toContain('Dump do ERP'));
    fireEvent.change(editor, { target: { value: "Write-Host 'novo'" } });
    fireEvent.click(screen.getByText('Usar script'));
    await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0][1]).toBe('ps1');
    await waitFor(() => expect(screen.getAllByRole('dialog')).toHaveLength(1));
    expect((within(task).getByLabelText('Script ou executável') as HTMLInputElement).value).toMatch(/^C:\\ProgramData\\KyriosChronos\\scripts\\/);
  });

  it('script que já mora na pasta de scripts mantém o nome; de fora vira cópia', () => {
    const dir = 'C:\\ProgramData\\KyriosChronos\\scripts';
    expect(scriptName(`${dir}\\Limpeza_ab12cd34.ps1`, dir, 'Outro', 'x')).toBe('Limpeza_ab12cd34');
    expect(scriptName('C:\\Scripts\\a.ps1', dir, 'Backup', '12345678-90ab')).toBe('Backup_12345678');
  });
});

function LinkHarness() {
  useExternalLinks();
  return <><a href="https://github.com/L1NDS0N/KyriosKronou">site</a><a href="#secao">âncora</a></>;
}

describe('política de links', () => {
  it('link externo vai para o navegador do sistema; âncora interna não', async () => {
    const spy = vi.spyOn(api.links, 'openExternal').mockResolvedValue(undefined);
    wrap(<LinkHarness />);
    const ext = new MouseEvent('click', { bubbles: true, cancelable: true });
    screen.getByText('site').dispatchEvent(ext);
    expect(ext.defaultPrevented).toBe(true);
    expect(spy).toHaveBeenCalledWith('https://github.com/L1NDS0N/KyriosKronou');
    const inner = new MouseEvent('click', { bubbles: true, cancelable: true });
    screen.getByText('âncora').dispatchEvent(inner);
    expect(spy).toHaveBeenCalledTimes(1);
  });

  it('link recusado pelo backend mostra o motivo traduzido', async () => {
    vi.spyOn(api.links, 'openExternal').mockRejectedValue({ code: 'error.files', message: 'link.schemeNotAllowed' });
    const alert = vi.spyOn(window, 'alert').mockImplementation(() => undefined);
    wrap(<LinkHarness />);
    fireEvent.click(screen.getByText('site'));
    await waitFor(() => expect(alert).toHaveBeenCalledWith('Só links http, https e mailto abrem no navegador.'));
  });
});
