import { useEffect, useRef, useState } from 'react';
import { Activity } from 'lucide-react';
import { api } from '../../api/client';
import type { RunDetail, RunLine } from '../../api/types';
import { Badge, Button, Callout, Modal } from '../../components/ui';
import { useI18n } from '../../i18n';
import { maybeKey } from '../../lib/format';
import { elapsed, kindLabel, statusLabel, statusTone, stepLabel } from './labels';

export const VIEW_POLL_MS = 700;
/** A tela guarda no máximo o mesmo que o banco guarda por execução. */
const MAX_VIEW_LINES = 2000;

/** Uma execução por vez, ao vivo: passos, progresso e saída. Só uma de
 *  propósito — acompanhar várias juntas vira ruído e multiplica as leituras. */
export function RunViewer({ runId, onClose }: { runId: string; onClose(): void }) {
  const { t } = useI18n();
  const [detail, setDetail] = useState<RunDetail | null>(null);
  const [lines, setLines] = useState<RunLine[]>([]);
  const [gone, setGone] = useState(false);
  const [follow, setFollow] = useState(true);
  const lastSeq = useRef(0);
  const logRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let alive = true;
    let timer: number | undefined;
    const tick = async () => {
      try {
        const d = await api.runs.detail(runId, lastSeq.current);
        if (!alive) return;
        if (!d) { setGone(true); return; }
        setDetail(d);
        if (d.lines.length) setLines((prev) => [...prev, ...d.lines].slice(-MAX_VIEW_LINES));
        lastSeq.current = d.lastSeq;
        // Termina de ler o que sobrou antes de parar; depois, para de vez.
        if (d.status !== 'running' && d.lines.length === 0) return;
      } catch {
        // Leitura falha: tenta no próximo ciclo.
      }
      if (alive) timer = window.setTimeout(() => void tick(), VIEW_POLL_MS);
    };
    void tick();
    return () => { alive = false; window.clearTimeout(timer); };
  }, [runId]);

  useEffect(() => {
    if (follow && logRef.current) logRef.current.scrollTop = logRef.current.scrollHeight;
  }, [lines, follow]);

  const status = detail?.status;
  return (
    <Modal title={t('runs.watching')} icon={Activity} size="wide" onClose={onClose} footer={<Button onClick={onClose}>{t('runs.close')}</Button>}>
      {gone && <Callout>{t('runs.gone')}</Callout>}
      {detail && (
        <div className="run-view">
          <div className="run-head">
            <div>
              <div className="run-name">{detail.name}</div>
              <div className="run-meta">
                {[kindLabel(t, detail.kind), elapsed(detail.elapsedMs), stepLabel(t, detail.currentStepLabel), detail.thisProcess ? t('runs.byWindow') : t('runs.byService')].filter(Boolean).join(' · ')}
              </div>
            </div>
            {status && <Badge tone={statusTone(status)}>{statusLabel(t, status)}</Badge>}
          </div>
          {status === 'abandoned' && <Callout tone="red">{t('runs.abandonedHint')}</Callout>}
          {detail.message && status !== 'running' && <div className="run-message">{maybeKey(t, detail.message)}</div>}

          <div className="run-progress" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={detail.percent} aria-label={t('runs.progress')}>
            <div className="run-progress-bar"><div className="run-progress-fill" data-state={status} style={{ width: `${detail.percent}%` }} /></div>
            <span className="run-progress-pct">{detail.percent}%</span>
          </div>

          <ol className="run-steps">
            {detail.steps.map((s, i) => (
              <li key={i} className="run-step" data-state={s.state}>
                <span className="run-step-mark" aria-hidden />
                <span className="run-step-label">{stepLabel(t, s.label)}</span>
                {s.detail && <span className="run-step-detail">{s.detail}</span>}
                {s.endedAt && <span className="run-step-time">{elapsed(s.endedAt - s.startedAt)}</span>}
              </li>
            ))}
          </ol>

          <div className="run-log-head">
            <span>{t('runs.output')}</span>
            <label className="run-follow"><input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} /> {t('runs.follow')}</label>
          </div>
          <div ref={logRef} className="run-log" role="log" aria-live="off">
            {lines.length === 0 ? <div className="run-log-empty">{t('runs.waitingOutput')}</div>
              : lines.map((l) => <div key={l.seq} className="run-log-line" data-stream={l.stream}>{l.text}</div>)}
          </div>
        </div>
      )}
    </Modal>
  );
}
