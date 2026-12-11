import { CircleAlert, CircleCheck, CircleX, Lock, Timer } from 'lucide-react';
import type { BackupStatus, RetentionStatus, RunStatus, SyncStatus } from '../../api/types';
import { Badge } from '../../components/ui';
import { useI18n } from '../../i18n';

const LOOK = {
  success: { tone: 'green', icon: CircleCheck },
  error: { tone: 'red', icon: CircleX },
  timeout: { tone: 'amber', icon: Timer },
  partial: { tone: 'amber', icon: CircleAlert },
  busy: { tone: 'amber', icon: Lock },
} as const;

export function StatusBadge({ status }: { status: RunStatus | BackupStatus | RetentionStatus | SyncStatus }) {
  const { t } = useI18n();
  const { tone, icon } = LOOK[status];
  return <Badge tone={tone} icon={icon}>{t(`status.${status}`)}</Badge>;
}
