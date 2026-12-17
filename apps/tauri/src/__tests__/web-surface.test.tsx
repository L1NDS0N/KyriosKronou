// O que some no painel web: botões que só fazem sentido na máquina (diálogo
// nativo, Explorer, editor de script, importar/exportar por arquivo, UAC) e
// as consultas que a conta não pode fazer. `isWeb` é decidido na compilação;
// aqui ele é forçado, e os dados vêm do backend de prévia.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';

vi.mock('../api/client', async (orig) => ({ ...(await orig<typeof import('../api/client')>()), isWeb: true }));

import { I18nProvider } from '../i18n';
import { api } from '../api/client';
import { webRoute } from '../api/web';
import { PathInput } from '../components/ui';
import { TasksPage } from '../features/tasks/TasksPage';
import { BackupsPage } from '../features/backups/BackupsPage';
import { HistoryPage } from '../features/history/HistoryPage';
import { resetRunsStore, setRunsAllowed, useActiveRuns } from '../features/runs/store';

const wrap = (ui: React.ReactNode) => {
  localStorage.setItem('kyrios.lang', 'pt-BR');
  return render(<I18nProvider>{ui}</I18nProvider>);
};

describe('painel web: o que é da máquina não aparece', () => {
  afterEach(() => { cleanup(); vi.restoreAllMocks(); resetRunsStore(); });

  it('caminho é texto simples: sem Procurar e sem listar pastas do servidor', () => {
    const suggest = vi.spyOn(api.files, 'suggest');
    const validate = vi.spyOn(api.files, 'validate');
    const onChange = vi.fn();
    wrap(<PathInput id="p" value={"C:\\x"} onChange={onChange} kind="directory" />);
    expect(screen.queryByText('Procurar…')).toBeNull();
    const input = screen.getByDisplayValue('C:\\x');
    expect(input.getAttribute('role')).toBeNull();
    fireEvent.click(input);
    fireEvent.change(input, { target: { value: 'D:\\' } });
    fireEvent.blur(input);
    expect(onChange).toHaveBeenCalledWith('D:\\');
    expect(suggest).not.toHaveBeenCalled();
    expect(validate).not.toHaveBeenCalled();
  });

  it('tarefas: sem importar/exportar nem editor de script; criação rápida fica', async () => {
    wrap(<TasksPage />);
    await screen.findByText('Backup MySQL diário');
    expect(screen.queryByText('Importar')).toBeNull();
    expect(screen.queryByText('Exportar')).toBeNull();
    expect(screen.getByText('Criação rápida')).toBeTruthy();
    fireEvent.click(screen.getByText('Nova Tarefa'));
    expect(screen.queryByText('Editor')).toBeNull();
  });

  it('backups e histórico: sem Explorer, sem exportar/importar perfil ou histórico', async () => {
    wrap(<BackupsPage />);
    await screen.findAllByText('ERP produção');
    expect(screen.queryByText('Importar perfil')).toBeNull();
    expect(screen.queryByLabelText('Abrir pasta de backup')).toBeNull();
    expect(screen.queryByLabelText('Exportar perfil (sem senhas)')).toBeNull();
    expect(screen.queryByLabelText('Mostrar no Explorer')).toBeNull();
    cleanup();
    wrap(<HistoryPage />);
    expect(screen.queryByText('Exportar CSV')).toBeNull();
    expect(screen.getByText('Atualizar')).toBeTruthy();
  });

  it('sem runs:view a barra não consulta (cada 403 iria para a auditoria)', async () => {
    const active = vi.spyOn(api.runs, 'active');
    setRunsAllowed(false);
    function Probe() { useActiveRuns(); return null; }
    wrap(<Probe />);
    await new Promise((r) => setTimeout(r, 20));
    expect(active).not.toHaveBeenCalled();
    cleanup();
    resetRunsStore();
    wrap(<Probe />);
    await vi.waitFor(() => expect(active).toHaveBeenCalled());
  });

  it('comandos novos têm rota; os da máquina continuam sem', () => {
    expect(webRoute('run_detail', { runId: 'a/b', sinceSeq: 3 })).toEqual({ method: 'GET', path: '/api/runs/a%2Fb?since=3' });
    expect(webRoute('run_for_target', { targetId: 't1' })).toEqual({ method: 'GET', path: '/api/runs/target/t1' });
    expect(webRoute('get_calendar', { from: '2026-01-01T00:00:00Z', to: '2026-01-02T00:00:00Z', includeDisabled: false })?.path)
      .toBe('/api/calendar?from=2026-01-01T00%3A00%3A00Z&to=2026-01-02T00%3A00%3A00Z&includeDisabled=false');
    expect(webRoute('check_schedule_conflicts', { expression: '0 3 * * *' })).toMatchObject({ method: 'POST', path: '/api/schedule/conflicts' });
    expect(webRoute('network_save_folder_hooks', { id: 'x y', hooks: { preTaskId: '' } })).toEqual({ method: 'PUT', path: '/api/network/hooks/x%20y', body: { hooks: { preTaskId: '' } } });
    expect(webRoute('network_remove_instance', { id: 'i1' })).toEqual({ method: 'DELETE', path: '/api/network/instances/i1' });
    expect(webRoute('log_renderer_error', { message: 'm' })).toMatchObject({ method: 'POST', path: '/api/renderer-error' });
    for (const cmd of ['browse_folder', 'browse_file', 'suggest_path', 'validate_path', 'reveal_backup_artifact', 'open_backup_folder', 'read_script_file', 'save_script_file',
      'get_scripts_dir', 'open_external_link', 'export_tasks', 'import_tasks', 'export_backup_profile', 'import_backup_profile', 'export_history', 'network_install',
      'backup_tool_config', 'set_backup_tool_config']) {
      expect(webRoute(cmd), cmd).toBeNull();
    }
  });
});
