import { useMemo, useState } from 'react';
import { Pencil, Play, Plus, RotateCw, Server, ShieldAlert, Square, Trash2, Wrench } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { NssmOp, NssmService, NssmState } from '../../api/types';
import { Badge, Button, Callout, Card, EmptyState, SearchInput, Toolbar } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';
import { ServiceFormModal } from './ServiceFormModal';

const tone = (s: NssmState) => (s === 'running' ? 'green' : s === 'stopped' ? 'red' : 'amber');

export function ServicesPage() {
  const { t } = useI18n();
  const status = useAsync(() => api.nssm.status());
  const services = useAsync(() => (status.data?.installed ? api.nssm.list() : Promise.resolve([] as NssmService[])), [status.data?.installed]);
  const [query, setQuery] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<{ service?: NssmService } | null>(null);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (services.data ?? []).filter((s) => !q || `${s.name} ${s.params.displayName} ${s.params.application}`.toLowerCase().includes(q));
  }, [services.data, query]);

  const run = async (op: NssmOp) => {
    setError(null);
    setBusy(op.name);
    try { await api.nssm.apply(op); } catch (e) { setError(errorText(t, e)); } finally { setBusy(null); void services.reload(); }
  };

  const remove = (s: NssmService) => {
    if (window.confirm(t('services.confirmRemove', { name: s.name }))) void run({ op: 'remove', name: s.name });
  };

  if (status.data && !status.data.installed) {
    return <Card><EmptyState icon={Wrench} title={t('services.nssmMissingTitle')} text={t('services.nssmMissingText')} /></Card>;
  }

  return (
    <>
      <Toolbar
        left={<SearchInput value={query} onChange={setQuery} placeholder={t('common.search')} />}
        // Na web os serviços são só leitura: alterar pede UAC na máquina.
        right={isWeb ? undefined : <Button variant="primary" icon={Plus} onClick={() => setEditing({})}>{t('services.new')}</Button>}
      />
      <p className="field-hint"><ShieldAlert aria-hidden size={14} /> {isWeb ? t('web.desktopOnly') : t('services.uacHint')}{status.data?.version && ` · NSSM ${status.data.version}`}</p>
      {(error || services.error) && <Callout tone="red">{error ?? errorText(t, services.error)}</Callout>}
      {services.data && visible.length === 0 && <EmptyState icon={Server} title={t('services.emptyTitle')} text={t('services.emptyText')} />}

      {visible.map((s) => {
        const running = s.state === 'running';
        const isBusy = busy === s.name;
        return (
          <article key={s.name} className="list-item">
            <div className="list-item-main">
              <div className="list-item-title">
                {s.params.displayName || s.name}
                <Badge tone={tone(s.state)}>{t(`services.states.${s.state}`)}</Badge>
                {s.params.startup && <Badge>{t(`services.startup.${s.params.startup}`)}</Badge>}
              </div>
              <div className="list-item-meta">
                {s.params.displayName && <span>{s.name}</span>}
                <span><code>{s.params.application}{s.params.parameters && ` ${s.params.parameters}`}</code></span>
                {s.params.description && <span>{s.params.description}</span>}
              </div>
            </div>
            {!isWeb && <div className="list-item-actions">
              {running
                ? <Button size="sm" icon={Square} disabled={isBusy} onClick={() => void run({ op: 'stop', name: s.name })}>{t('services.stop')}</Button>
                : <Button size="sm" icon={Play} disabled={isBusy} onClick={() => void run({ op: 'start', name: s.name })}>{t('services.start')}</Button>}
              <Button size="sm" icon={RotateCw} disabled={isBusy || !running} onClick={() => void run({ op: 'restart', name: s.name })}>{t('services.restart')}</Button>
              <Button size="sm" icon={Pencil} aria-label={t('common.edit')} title={t('common.edit')} onClick={() => setEditing({ service: s })} />
              <Button size="sm" variant="danger" icon={Trash2} aria-label={t('common.delete')} title={t('common.delete')} disabled={isBusy} onClick={() => remove(s)} />
            </div>}
          </article>
        );
      })}

      {editing && <ServiceFormModal service={editing.service} onClose={() => setEditing(null)} onSaved={() => { setEditing(null); void services.reload(); }} />}
    </>
  );
}
