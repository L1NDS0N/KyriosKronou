import { useState } from 'react';
import { useI18n } from '../../i18n';
import { RunViewer } from './RunViewer';
import { useRunFor } from './store';

/** Selo "executando N%" numa linha de lista; clicar abre a execução. Some
 *  quando nada roda para esse alvo — vale também para o que o serviço roda. */
export function RunningBadge({ targetId }: { targetId: string }) {
  const { t } = useI18n();
  const run = useRunFor(targetId);
  // Guarda o id: a execução termina e sai da lista, o visualizador fica.
  const [openId, setOpenId] = useState<string | null>(null);
  if (!run && !openId) return null;
  return (
    <>
      {run && (
        <button type="button" className="badge badge-running" data-tone="amber" title={t('runs.clickToWatch')} onClick={() => setOpenId(run.runId)}>
          <span className="badge-spin" aria-hidden />
          {t('runs.runningBadge', { percent: run.percent })}
        </button>
      )}
      {openId && <RunViewer runId={openId} onClose={() => setOpenId(null)} />}
    </>
  );
}
