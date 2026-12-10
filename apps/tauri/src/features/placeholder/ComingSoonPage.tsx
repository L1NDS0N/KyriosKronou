import { Hourglass } from 'lucide-react';
import { Card, EmptyState } from '../../components/ui';
import { useI18n, type MessageKey } from '../../i18n';

/** Tela ainda não portada do Electron. Some quando a feature chegar. */
export function placeholder(feature: MessageKey) {
  return function ComingSoonPage() {
    const { t } = useI18n();
    return (
      <Card>
        <EmptyState icon={Hourglass} title={t('soon.title')} text={t('soon.text', { feature: t(feature) })} />
      </Card>
    );
  };
}
