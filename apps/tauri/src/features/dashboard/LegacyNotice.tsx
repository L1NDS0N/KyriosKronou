import { History } from 'lucide-react';
import { api } from '../../api/client';
import { Callout, Card } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';

/** Aviso pós-substituição do Electron. Some sozinho numa instalação nova
 *  (nada importado) e fica enquanto houver perfil que esta versão não roda. */
export function LegacyNotice() {
  const { t } = useI18n();
  const { data: r } = useAsync(() => api.legacy.report());
  if (!r) return null;
  const pending = r.pendingSyncProfiles + r.pendingRetentionProfiles;
  const damaged = r.filesDamaged ?? [];
  if (damaged.length + r.tasksImported + r.historyImported + r.backupsImported + (r.retentionImported ?? 0) + (r.syncsImported ?? 0) + pending === 0) return null;
  return (
    <Card title={t('legacy.title')} icon={History}>
      {(r.tasksImported > 0 || r.historyImported > 0) && <Callout>{t('legacy.imported', { tasks: r.tasksImported, history: r.historyImported })}</Callout>}
      {pending > 0 && (
        <Callout tone="red">
          {t('legacy.pending', { sync: r.pendingSyncProfiles, retention: r.pendingRetentionProfiles })}
        </Callout>
      )}
      {r.backupsImported > 0 && <Callout>{t('legacy.backups', { n: r.backupsImported, history: r.backupHistoryImported })}</Callout>}
      {(r.retentionImported ?? 0) > 0 && <Callout>{t('legacy.retention', { n: r.retentionImported ?? 0, history: r.retentionHistoryImported ?? 0 })}</Callout>}
      {(r.retentionDisabled ?? []).length > 0 && <Callout tone="red">{t('legacy.retentionDisabled', { names: (r.retentionDisabled ?? []).join(', ') })}</Callout>}
      {(r.syncsImported ?? 0) > 0 && <Callout>{t('legacy.syncs', { n: r.syncsImported ?? 0, history: r.syncHistoryImported ?? 0 })}</Callout>}
      {(r.syncsDisabled ?? []).length > 0 && <Callout tone="red">{t('legacy.syncsDisabled', { names: (r.syncsDisabled ?? []).join(', ') })}</Callout>}
      {(r.syncsMirrorOff ?? []).length > 0 && <Callout tone="red">{t('legacy.syncsMirrorOff', { names: (r.syncsMirrorOff ?? []).join(', ') })}</Callout>}
      {damaged.length > 0 && <Callout tone="red">{t('legacy.filesDamaged', { names: damaged.join(', ') })}</Callout>}
      {r.backupsWithUploads.length > 0 && <Callout>{t('legacy.uploads', { names: r.backupsWithUploads.join(', ') })}</Callout>}
      {r.backupsNssm.length > 0 && <Callout>{t('legacy.backupsNssm', { names: r.backupsNssm.join(', ') })}</Callout>}
      {r.tasksNssm.length > 0 && <Callout>{t('legacy.nssm', { names: r.tasksNssm.join(', ') })}</Callout>}
      {r.tasksInvalidCron.length > 0 && <Callout tone="red">{t('legacy.invalidCron', { names: r.tasksInvalidCron.join(', ') })}</Callout>}
    </Card>
  );
}
