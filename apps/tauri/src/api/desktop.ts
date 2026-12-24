// Transporte da janela. No modo direto, cada comando é do Rust da janela. No
// modo serviço (`--via-service`), o que é dado vira um pedido ao serviço, com
// as mesmas rotas do painel web (`web.ts`) mais as da máquina, abaixo; o que é
// desta janela (diálogo, Explorer, bandeja, UAC, atualização) continua nela.
// Só o `client.ts` usa este módulo.
import { invoke } from '@tauri-apps/api/core';
import type { ApiError, WindowBackend } from './types';
import { webRoute, type Target } from './web';

type Args = Record<string, unknown>;
const enc = encodeURIComponent;

/** Rotas que o painel web não tem (`kyrios-web/src/window.rs`). */
const LOCAL: Record<string, (a: Args) => Target> = {
  service_account: () => ({ method: 'GET', path: '/local/me' }),
  backup_tool_config: () => ({ method: 'GET', path: '/local/tool-config' }),
  set_backup_tool_config: (a) => ({ method: 'PUT', path: '/local/tool-config', body: a.config }),
  web_access_get: () => ({ method: 'GET', path: '/local/web-access' }),
  web_access_set_server: (a) => ({ method: 'PUT', path: '/local/web-access', body: { enabled: a.enabled, port: a.port, bindAll: a.bindAll } }),
  web_user_add: (a) => ({ method: 'POST', path: '/local/web-access/users', body: { login: a.login } }),
  web_user_remove: (a) => ({ method: 'DELETE', path: `/local/web-access/users/${enc(String(a.login))}` }),
  web_user_set_scopes: (a) => ({ method: 'PUT', path: `/local/web-access/users/${enc(String(a.login))}`, body: { scopes: a.scopes } }),
  get_scripts_dir: () => ({ method: 'GET', path: '/local/scripts' }),
  save_script_file: (a) => ({ method: 'POST', path: '/local/scripts', body: { name: a.name, scriptType: a.scriptType, content: a.content } }),
  network_login_start: () => ({ method: 'POST', path: '/local/network/login/start' }),
  network_login_poll: (a) => ({ method: 'POST', path: '/local/network/login/poll', body: { deviceCode: a.deviceCode } }),
  network_logout: () => ({ method: 'POST', path: '/local/network/logout' }),
};

/** Ficam na janela nos dois modos. Escrito por extenso: comando novo sem rota
 *  e fora desta lista falha no teste, em vez de falhar no cliente. */
export const WINDOW_COMMANDS: ReadonlySet<string> = new Set([
  'window_backend', 'service_status', 'service_control', 'update_state', 'update_check', 'update_install',
  'set_tray_labels', 'get_window_prefs', 'set_window_prefs', 'open_external_link',
  // Leem o que a conta desta janela enxerga, ou nada além dos argumentos.
  'browse_folder', 'browse_file', 'suggest_path', 'validate_path', 'cron_preview', 'nssm_status', 'nssm_list', 'nssm_apply',
  // Metade daqui (o arquivo), metade do serviço (o conteúdo): o Rust da
  // janela faz o pedido.
  'export_tasks', 'import_tasks', 'export_backup_profile', 'import_backup_profile', 'export_history', 'export_logs',
  'reveal_backup_artifact', 'open_backup_folder', 'read_script_file', 'network_install',
]);

export function serviceRoute(cmd: string, args: Args = {}): Target | null {
  if (WINDOW_COMMANDS.has(cmd)) return null;
  return LOCAL[cmd]?.(args) ?? webRoute(cmd, args);
}

/** O serviço parou de atender (ou voltou): a raiz mostra o aviso. */
export const SERVICE_EVENT = 'kyrios:service';

let mode: Promise<WindowBackend> | undefined;
let up = true;

function report(now: boolean) {
  if (now === up) return;
  up = now;
  window.dispatchEvent(new CustomEvent(SERVICE_EVENT, { detail: now }));
}

export async function desktopCall<T>(cmd: string, args: Args = {}): Promise<T> {
  // Decidido uma vez, ao abrir.
  mode ??= invoke<WindowBackend>('window_backend');
  const target = (await mode) === 'service' ? serviceRoute(cmd, args) : null;
  if (!target) return invoke<T>(cmd, args);
  try {
    const v = await invoke<T>('service_request', { method: target.method, path: target.path, body: target.body });
    report(true);
    return v;
  } catch (e) {
    report((e as Partial<ApiError> | null)?.code !== 'service.offline');
    throw e;
  }
}
