import { useSchedulerStatus } from '../../hooks/useSchedulerStatus';
import { useI18n } from '../../i18n';

export function SchedulerPill() {
  const { t } = useI18n();
  const { data } = useSchedulerStatus();
  const text = !data?.owner
    ? t('scheduler.starting')
    : data.thisWindowOwns
      ? t('scheduler.thisWindow')
      : data.owner.role === 'service'
        ? t('scheduler.byService')
        : t('scheduler.byOtherWindow');
  const title = data?.owner ? `${data.owner.role} · pid ${data.owner.pid} · ${data.owner.host}` : undefined;
  return <div className="pill" title={title}><span className="pill-dot" data-passive={data && !data.thisWindowOwns ? '' : undefined} />{text}</div>;
}
