import type { SyncPreview } from '../../api/types';
import { Callout } from '../../components/ui';
import { useI18n } from '../../i18n';
import { formatBytes } from '../../lib/format';
import { reasonText } from '../retention/PlanView';

const SHOW = 50;

/** A simulação vem inteira do backend (mesmo planejador da execução). */
export function SyncPreviewView({ preview: p }: { preview: SyncPreview }) {
  const { t } = useI18n();
  const { plan } = p;
  const unreadable = plan.unreadable.length > 0 && (
    <Callout tone="red">
      <div>{t('sync.sourceUnreadable')}</div>
      <ul className="list-item-meta plan-list">{plan.unreadable.slice(0, SHOW).map((rel) => <li key={rel}>{rel}</li>)}</ul>
    </Callout>
  );
  if (plan.copy.length + plan.delete.length + p.retention.length === 0) return <>{unreadable}<Callout>{t('sync.previewNothing')}</Callout></>;
  return (
    <>
      {unreadable}
      <Callout>
        <div>{t('sync.previewSummary', { copy: plan.copy.length, size: formatBytes(plan.copyBytes), skipped: plan.skipped, total: plan.totalSource })}</div>
        {plan.copy.length > 0 && (
          <ul className="list-item-meta plan-list">
            {plan.copy.slice(0, SHOW).map((c) => <li key={c.rel}><span>{c.rel}</span> · {formatBytes(c.size)} · {t(`sync.reasons.${c.reason}`)}</li>)}
          </ul>
        )}
        {plan.copy.length > SHOW && <div>{t('sync.previewMore', { n: plan.copy.length - SHOW })}</div>}
      </Callout>
      {plan.delete.length > 0 && (
        <Callout tone="red">
          <div>{t('sync.previewMirror', { n: plan.delete.length })}</div>
          <ul className="list-item-meta plan-list">{plan.delete.slice(0, SHOW).map((d) => <li key={d.rel}>{d.rel} · {formatBytes(d.size)}</li>)}</ul>
          {plan.delete.length > SHOW && <div>{t('sync.previewMore', { n: plan.delete.length - SHOW })}</div>}
        </Callout>
      )}
      {p.retention.length > 0 && (
        <Callout tone="red">
          <div>{t('sync.previewRetention', { n: p.retention.length, size: formatBytes(p.retentionBytes) })}</div>
          <ul className="list-item-meta plan-list">{p.retention.slice(0, SHOW).map((v) => <li key={v.rel}>{v.rel} · {formatBytes(v.size)} · {reasonText(t, v)}</li>)}</ul>
        </Callout>
      )}
    </>
  );
}
