// Criação rápida em lote (porta `quickCreate.js`): uma tarefa por linha,
// `cron | nome | script | [argumentos] | [descrição]`. Aqui só o texto é
// interpretado; validar o cron e procurar colisão é do backend, com o mesmo
// parser do agendador.
import type { TaskInput } from '../../api/types';

export type QuickError =
  | { key: 'minFields' }
  | { key: 'noName' }
  | { key: 'noScript' }
  | { key: 'quote' }
  | { key: 'ext'; ext: string };

export interface QuickLine {
  lineNum: number;
  raw: string;
  cron: string;
  name: string;
  script: string;
  args: string[];
  description: string;
  /** Problema que dispensa o backend; o cron é conferido depois. */
  error: QuickError | null;
}

/** O executor sabe rodar estes (ScriptKind: ps1, bat, exe). O Electron
 *  aceitava .py/.js/.sh, que aqui virariam "exe" e falhariam no spawn. */
export const SCRIPT_EXTENSIONS = ['.ps1', '.bat', '.cmd', '.exe'];

const SHORTHANDS: Record<string, string> = {
  'every minute': '* * * * *',
  'every hour': '0 * * * *',
  'every day': '0 0 * * *',
  'every week': '0 0 * * 0',
  'every month': '0 0 1 * *',
  minutely: '* * * * *',
  hourly: '0 * * * *',
  daily: '0 0 * * *',
  weekly: '0 0 * * 0',
  monthly: '0 0 1 * *',
  weekdays: '0 9 * * 1-5',
  weekends: '0 9 * * 0,6',
};

/** Atalhos e erros comuns do jeito que o Electron corrigia: `daily`,
 *  `02:30` → `30 2 * * *`, `15` → `15 * * * *`, campos faltando viram `*`.
 *  O resultado ainda passa pelo parser do Rust. */
export function autoCorrectCron(expr: string): string {
  const c = expr.trim().replace(/\s+/g, ' ').replace(/,\s*$/, '');
  if (!c) return '';
  const short = SHORTHANDS[c.toLowerCase()];
  if (short) return short;
  if (/^\d{1,2}$/.test(c) && Number(c) <= 59) return `${Number(c)} * * * *`;
  const hm = /^(\d{1,2}):(\d{2})$/.exec(c);
  if (hm) return `${Number(hm[2])} ${Number(hm[1])} * * *`;
  const fields = c.split(' ');
  while (fields.length < 5) fields.push('*');
  return fields.slice(0, 5).join(' ');
}

/** Argumentos separados por espaço; aspas duplas agrupam (caminho com
 *  espaço). `null` se uma aspa ficou aberta. */
export function splitArgs(s: string): string[] | null {
  const out: string[] = [];
  let cur = '';
  let quoted = false;
  let has = false;
  for (const ch of s) {
    if (ch === '"') { quoted = !quoted; has = true; continue; }
    if (!quoted && /\s/.test(ch)) {
      if (has) out.push(cur);
      cur = ''; has = false;
      continue;
    }
    cur += ch; has = true;
  }
  if (quoted) return null;
  if (has) out.push(cur);
  return out;
}

function extOf(path: string): string {
  const dot = path.lastIndexOf('.');
  const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  return dot > slash ? path.slice(dot).toLowerCase() : '';
}

export function parseQuickText(text: string): QuickLine[] {
  return text
    .split('\n')
    .filter((l) => l.trim())
    .map((raw, i) => {
      const parts = raw.split('|').map((p) => p.trim());
      const [cronRaw = '', name = '', script = '', argsRaw = '', description = ''] = parts;
      const args = splitArgs(argsRaw);
      const line: QuickLine = { lineNum: i + 1, raw, cron: autoCorrectCron(cronRaw), name, script, args: args ?? [], description, error: null };
      const ext = extOf(script);
      if (parts.length < 3) line.error = { key: 'minFields' };
      else if (!name) line.error = { key: 'noName' };
      else if (!script) line.error = { key: 'noScript' };
      else if (!SCRIPT_EXTENSIONS.includes(ext)) line.error = { key: 'ext', ext: ext || '—' };
      else if (args === null) line.error = { key: 'quote' };
      return line;
    });
}

export function toTaskInput(l: QuickLine): TaskInput {
  return { name: l.name, cronExpression: l.cron, scriptPath: l.script, arguments: l.args, description: l.description, enabled: true };
}
