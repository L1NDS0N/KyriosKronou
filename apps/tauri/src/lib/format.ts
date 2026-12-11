import type { CronDescription } from '../api/types';
import { isApiError } from '../api/types';
import type { Lang, MessageKey } from '../i18n';

type T = (key: MessageKey, vars?: Record<string, string | number>) => string;

const pad = (n: number) => String(n).padStart(2, '0');

export function describeCron(t: T, d: CronDescription): string {
  const time = 'hour' in d ? `${pad(d.hour)}:${pad(d.minute)}` : '';
  switch (d.kind) {
    case 'everyMinute': return t('cron.everyMinute');
    case 'everyNMinutes': return t('cron.everyNMinutes', { n: d.n });
    case 'everyNHours': return t('cron.everyNHours', { n: d.n, minute: d.minute });
    case 'dailyAt': return t('cron.dailyAt', { time });
    case 'weeklyAt': {
      const names = t('cron.days').split(',');
      return t('cron.weeklyAt', { days: d.days.map((i) => names[i]).join(', '), time });
    }
    case 'monthlyAt': return t('cron.monthlyAt', { day: d.day, time });
    case 'custom': return t('cron.custom', { expression: d.expression });
  }
}

export function formatDateTime(lang: Lang, iso: string): string {
  return new Intl.DateTimeFormat(lang, { dateStyle: 'short', timeStyle: 'short' }).format(new Date(iso));
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)} s`;
  return `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`;
}

/** Mensagem que pode ser chave de i18n (`tool.mysqldumpMissing`), com ou sem
 *  parâmetros, ou texto cru vindo de fora (`1045 Access denied`, do servidor de banco). */
export function maybeKey(t: T, message: string): string {
  // `chave|a|b`: chave com parâmetros posicionais ({0}, {1}), usado quando o
  // backend precisa mandar dados junto (ex.: as duas chaves SFTP).
  const [key, ...args] = message.split('|');
  if (!/^[a-z]+\.[A-Za-z.]+$/.test(key)) return message;
  const translated = t(key as MessageKey, Object.fromEntries(args.map((a, i) => [String(i), a])));
  return translated === key ? message : translated;
}

/** Erro do backend → texto traduzido pelo `code`. */
export function errorText(t: T, e: unknown): string {
  if (isApiError(e)) {
    const translated = t(e.code as MessageKey);
    return translated === e.code ? maybeKey(t, e.message) : translated;
  }
  return t('error.unknown');
}

export function formatBytes(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return i === 0 ? `${bytes} B` : `${v.toFixed(1)} ${units[i]}`;
}
