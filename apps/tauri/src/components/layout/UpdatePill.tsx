import { ArrowUpCircle } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useUpdate } from '../../hooks/useUpdate';

/** Só aparece com versão nova: o resto vive em Configurações. */
export function UpdatePill({ onOpen }: { onOpen(): void }) {
  const { t } = useI18n();
  const [s] = useUpdate();
  if (!s || (s.status !== 'available' && s.status !== 'downloading')) return null;
  return (
    <button type="button" className="pill pill-action" onClick={onOpen}>
      <ArrowUpCircle aria-hidden size={14} />
      {s.status === 'downloading' ? t('update.downloading', { percent: s.percent }) : t('update.availablePill', { v: s.version })}
    </button>
  );
}
