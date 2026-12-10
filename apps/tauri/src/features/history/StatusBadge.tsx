import { CircleCheck, CircleX, Timer } from 'lucide-react';
import type { RunStatus } from '../../api/types';
import { Badge } from '../../components/ui';
import { useI18n } from '../../i18n';

const LOOK = {
  success: { tone: 'green', icon: CircleCheck },
  error: { tone: 'red', icon: CircleX },
  timeout: { tone: 'amber', icon: Timer },
} as const;

export function StatusBadge({ status }: { status: RunStatus }) {
  const { t } = useI18n();
  const { tone, icon } = LOOK[status];
  return <Badge tone={tone} icon={icon}>{t(`status.${status}`)}</Badge>;
}
