import type { RetentionPlan, Verdict } from '../../api/types';
import { Callout } from '../../components/ui';
import { useI18n } from '../../i18n';
import { formatBytes, maybeKey } from '../../lib/format';

const SHOW = 50;

export function reasonText(t: ReturnType<typeof useI18n>['t'], v: Pick<Verdict, 'reason' | 'detail'>): string {
  return maybeKey(t, `retention.reasons.${v.reason}|${v.detail}`);
}

/** O que a execução faria agora — a mesma conta do backend, nada recalculado aqui. */
export function PlanView({ plan }: { plan: RetentionPlan }) {
  const { t } = useI18n();
  if (plan.delete.length === 0) return <Callout>{t('retention.previewNone')}</Callout>;
  return (
    <Callout tone="red">
      <div>{t('retention.previewSummary', { n: plan.delete.length, total: plan.totalFiles, size: formatBytes(plan.deleteBytes) })}</div>
      {plan.kept.length > 0 && <div>{t('retention.previewKept', { n: plan.kept.length })}</div>}
      <ul className="list-item-meta plan-list">
        {plan.delete.slice(0, SHOW).map((v) => (
          <li key={v.rel}><span>{v.rel}</span> · {formatBytes(v.size)} · {reasonText(t, v)}</li>
        ))}
      </ul>
      {plan.delete.length > SHOW && <div>{t('retention.previewMore', { n: plan.delete.length - SHOW })}</div>}
    </Callout>
  );
}
