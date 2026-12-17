import { useState } from 'react';
import { Activity } from 'lucide-react';
import type { RunSummary } from '../../api/types';
import { Modal } from '../../components/ui';
import { useI18n } from '../../i18n';
import { RunViewer } from './RunViewer';
import { kindLabel, stepLabel } from './labels';
import { useActiveRuns } from './store';

/** Barra fixa no rodapé: quantas execuções estão em curso (desta janela ou
 *  do serviço). Clicar escolhe UMA para acompanhar. */
export function RunStatusBar() {
  const { t } = useI18n();
  const runs = useActiveRuns();
  const [picking, setPicking] = useState(false);
  const [watching, setWatching] = useState<string | null>(null);
  const n = runs.length;

  const open = () => {
    // Uma só vai direto ao visualizador: menu de um item não ajuda ninguém.
    if (n === 1) setWatching(runs[0].runId);
    else if (n > 1) setPicking(true);
  };

  return (
    <>
      <footer className="statusbar">
        <button type="button" className="statusbar-runs" data-active={n > 0 || undefined} disabled={n === 0} onClick={open}>
          <span className="statusbar-dot" aria-hidden />
          <Activity aria-hidden />
          {n === 0 ? t('runs.none') : n === 1 ? t('runs.one') : t('runs.many', { n })}
        </button>
      </footer>
      {picking && (
        <RunPicker runs={runs} onPick={(id) => { setPicking(false); setWatching(id); }} onClose={() => setPicking(false)} />
      )}
      {watching && <RunViewer runId={watching} onClose={() => setWatching(null)} />}
    </>
  );
}

function RunPicker({ runs, onPick, onClose }: { runs: RunSummary[]; onPick(id: string): void; onClose(): void }) {
  const { t } = useI18n();
  return (
    <Modal title={t('runs.pickTitle')} icon={Activity} onClose={onClose}>
      <p className="field-hint">{t('runs.pickHint')}</p>
      <div className="run-picker">
        {runs.map((r) => (
          <button key={r.runId} type="button" className="run-pick" onClick={() => onPick(r.runId)}>
            <span className="run-pick-kind">{kindLabel(t, r.kind)}</span>
            <span className="run-pick-name">{r.name}</span>
            <span className="run-pick-step">{stepLabel(t, r.currentStepLabel)}</span>
            <span className="run-pick-pct">{r.percent}%</span>
          </button>
        ))}
      </div>
    </Modal>
  );
}
