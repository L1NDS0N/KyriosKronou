import { useMemo, useState } from 'react';
import { AlertTriangle, Download, FileText, RefreshCw, ScrollText, ShieldCheck } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { ExportFormat, LogEntry, LogKind } from '../../api/types';
import { Badge, Button, Callout, Card, DataTable, EmptyState, SearchInput, Select, Toolbar, type Column } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText, formatDateTime } from '../../lib/format';

const PAGE = 200;
const SINCE = { '1h': 1 / 24, '24h': 1, '7d': 7, '30d': 30 } as const;
type Since = keyof typeof SINCE;

const levelTone = (l: LogEntry['level']) => (l === 'ERROR' ? 'red' : l === 'WARN' ? 'amber' : undefined);

/** Campos `chave=valor` numa linha; a busca procura neles também. */
export const fieldsText = (e: LogEntry) => Object.entries(e.fields ?? {}).map(([k, v]) => `${k}=${v}`).join(' ');

export function filterLogs(rows: LogEntry[], text: string, level: string, sinceDays: number, now = Date.now()): LogEntry[] {
  const q = text.trim().toLowerCase();
  const from = now - sinceDays * 86_400_000;
  return rows.filter((e) => Date.parse(e.ts) >= from
    && (!level || e.level === level)
    && (!q || `${e.message} ${e.target} ${fieldsText(e)}`.toLowerCase().includes(q)));
}

export function LogsPage() {
  const { t, lang } = useI18n();
  const [kind, setKind] = useState<LogKind>('app');
  const [since, setSince] = useState<Since>('24h');
  const [text, setText] = useState('');
  const [level, setLevel] = useState('');
  const [shown, setShown] = useState(PAGE);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);
  // O arquivo guarda até 30 dias; a janela pedida decide quantos dias ler.
  const logs = useAsync(() => api.logs.read(kind, Math.ceil(SINCE[since])), [kind, since]);

  const rows = useMemo(() => filterLogs(logs.data ?? [], text, level, SINCE[since]), [logs.data, text, level, since]);
  const levels = useMemo(() => [...new Set((logs.data ?? []).map((e) => e.level))].sort(), [logs.data]);

  const switchKind = (k: LogKind) => { setKind(k); setLevel(''); setShown(PAGE); };
  const exportAs = async (format: ExportFormat) => {
    setNotice(null);
    try { setNotice({ ok: true, text: t('logs.exported', { path: await api.logs.export(kind, format, Math.ceil(SINCE[since])) }) }); }
    catch (e) { setNotice({ ok: false, text: errorText(t, e) }); }
  };

  const columns: Column<LogEntry>[] = [
    { key: 'ts', header: t('logs.when'), width: '150px', render: (e) => formatDateTime(lang, e.ts) },
    ...(kind === 'audit' ? [] : [{ key: 'level', header: t('logs.level'), width: '90px', render: (e: LogEntry) => <Badge tone={levelTone(e.level)}>{e.level}</Badge> }]),
    { key: 'src', header: t('logs.source'), width: '100px', render: (e) => t(`logs.sources.${e.source}`) },
    {
      key: 'msg', header: t('logs.message'),
      render: (e) => (
        <div className="log-line">
          <span>{e.message}</span>
          {e.fields && Object.keys(e.fields).length > 0 && (
            <span className="log-fields">{Object.entries(e.fields).map(([k, v]) => <code key={k}>{k}={v}</code>)}</span>
          )}
        </div>
      ),
    },
  ];

  const tabs: { id: LogKind; icon: typeof FileText }[] = [{ id: 'app', icon: ScrollText }, { id: 'errors', icon: AlertTriangle }, { id: 'audit', icon: ShieldCheck }];

  return (
    <>
      <Toolbar
        left={
          <div className="toolbar-group" role="tablist">
            {tabs.map((tab) => (
              <Button key={tab.id} role="tab" aria-selected={kind === tab.id} variant={kind === tab.id ? 'primary' : 'default'} icon={tab.icon} onClick={() => switchKind(tab.id)}>
                {t(`logs.tabs.${tab.id}`)}
              </Button>
            ))}
          </div>
        }
        right={
          <div className="toolbar-group">
            <Button icon={RefreshCw} onClick={() => void logs.reload()}>{t('common.refresh')}</Button>
            {/* Exportar grava no disco do servidor: só faz sentido na janela. */}
            {!isWeb && <Button icon={Download} onClick={() => void exportAs('csv')}>CSV</Button>}
            {!isWeb && <Button icon={Download} onClick={() => void exportAs('json')}>JSON</Button>}
          </div>
        }
      />
      <Toolbar
        left={
          <div className="toolbar-group">
            <SearchInput value={text} onChange={(v) => { setText(v); setShown(PAGE); }} placeholder={t('logs.search')} />
            {kind !== 'audit' && (
              <Select aria-label={t('logs.level')} value={level} onChange={(v) => { setLevel(v); setShown(PAGE); }} options={[{ value: '', label: t('logs.allLevels') }, ...levels.map((l) => ({ value: l, label: l }))]} />
            )}
            <Select aria-label={t('logs.period')} value={since} onChange={(v) => { setSince(v); setShown(PAGE); }} options={(Object.keys(SINCE) as Since[]).map((s) => ({ value: s, label: t(`logs.since.${s}`) }))} />
          </div>
        }
        right={<span className="field-hint">{t('logs.count', { n: rows.length, total: logs.data?.length ?? 0 })}</span>}
      />
      {notice && <Callout tone={notice.ok ? undefined : 'red'}>{notice.text}</Callout>}
      {logs.error && <Callout tone="red">{errorText(t, logs.error)}</Callout>}
      <Card flush>
        <DataTable columns={columns} rows={rows.slice(0, shown)} rowKey={(e) => `${e.ts}-${e.pid}-${e.message}-${fieldsText(e)}`} empty={<EmptyState icon={FileText} title={t('logs.empty')} />} />
      </Card>
      {rows.length > shown && <Button onClick={() => setShown(shown + PAGE)}>{t('logs.more', { n: rows.length - shown })}</Button>}
    </>
  );
}
