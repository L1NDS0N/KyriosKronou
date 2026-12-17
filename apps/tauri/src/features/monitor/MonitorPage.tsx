import { useEffect, useState } from 'react';
import { Activity, Cpu, HardDrive, MemoryStick, Network, Server } from 'lucide-react';
import { api } from '../../api/client';
import type { MetricHost, MetricSample } from '../../api/types';
import { Callout, Card, Sparkline, StatCard, StatsGrid } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText, formatBytes } from '../../lib/format';

const POLL_MS = 2000;
/** 30 min a cada 2 s, como o histórico do servidor. */
const KEEP = 900;

export const rate = (bps: number) => `${formatBytes(bps)}/s`;

/** Junta amostras novas ao histórico local sem repetir nem passar de `KEEP`. */
export function mergeSamples(prev: MetricSample[], next: MetricSample[]): MetricSample[] {
  const last = prev.length ? prev[prev.length - 1].t : -Infinity;
  return [...prev, ...next.filter((s) => s.t > last)].slice(-KEEP);
}

/** Monitor de recursos do servidor (CPU, memória, disco, rede, volumes). */
export function MonitorPage() {
  const { t } = useI18n();
  const [samples, setSamples] = useState<MetricSample[]>([]);
  const [host, setHost] = useState<MetricHost | null>(null);
  const [running, setRunning] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    let timer = 0;
    const tick = async () => {
      try {
        const c = await api.metrics.current();
        if (!alive) return;
        setRunning(c.running);
        setHost(c.host);
        if (c.sample) setSamples((p) => mergeSamples(p, [c.sample!]));
        setError(null);
      } catch (e) {
        if (alive) setError(errorText(t, e));
      }
      if (alive) timer = window.setTimeout(() => void tick(), POLL_MS);
    };
    void api.metrics.history().then((h) => alive && setSamples((p) => mergeSamples(h, p))).catch(() => undefined).finally(() => void tick());
    return () => { alive = false; window.clearTimeout(timer); };
  }, [t]);

  const s = samples[samples.length - 1];
  const col = <K extends keyof MetricSample>(k: K) => samples.map((x) => x[k] as number);

  return (
    <>
      {error && <Callout tone="red">{error}</Callout>}
      {!running && !s && <Callout>{t('monitor.notRunning')}</Callout>}
      {running && !s && !error && <p className="field-hint">{t('monitor.waiting')}</p>}
      {s && (
        <StatsGrid>
          <StatCard label={t('monitor.cpu')} value={`${s.cpuPct.toFixed(1)}%`} icon={Cpu} tone={s.cpuPct > 85 ? 'red' : 'primary'} />
          <StatCard label={t('monitor.memory')} value={`${s.memPct.toFixed(1)}%`} icon={MemoryStick} tone={s.memPct > 90 ? 'red' : 'primary'} />
          <StatCard label={t('monitor.diskIo')} value={rate(s.diskRead + s.diskWrite)} icon={HardDrive} />
          <StatCard label={t('monitor.network')} value={rate(s.netRecv + s.netSent)} icon={Network} />
        </StatsGrid>
      )}
      {s && (
        <div className="monitor-grid">
          <Card title={`${t('monitor.cpu')} · ${t('monitor.last30')}`} icon={Cpu}><Sparkline label={t('monitor.cpu')} max={100} series={[{ values: col('cpuPct'), tone: 'green' }]} /></Card>
          <Card title={`${t('monitor.memory')} · ${formatBytes(s.memUsed)} / ${formatBytes(s.memTotal)}`} icon={MemoryStick}><Sparkline label={t('monitor.memory')} max={100} series={[{ values: col('memPct'), tone: 'cyan' }]} /></Card>
          <Card title={`${t('monitor.diskIo')} · ${rate(s.diskRead)} ${t('monitor.read')} · ${rate(s.diskWrite)} ${t('monitor.write')}`} icon={HardDrive}>
            <Sparkline label={t('monitor.diskIo')} series={[{ values: col('diskRead'), tone: 'green' }, { values: col('diskWrite'), tone: 'amber' }]} />
          </Card>
          <Card title={`${t('monitor.network')} · ${rate(s.netRecv)} ${t('monitor.recv')} · ${rate(s.netSent)} ${t('monitor.sent')}`} icon={Network}>
            <Sparkline label={t('monitor.network')} series={[{ values: col('netRecv'), tone: 'green' }, { values: col('netSent'), tone: 'amber' }]} />
          </Card>
        </div>
      )}
      {s && s.volumes.length > 0 && (
        <Card title={t('monitor.volumes')} icon={HardDrive}>
          {s.volumes.map((v) => (
            <div key={v.drive} className="volume-row">
              <div className="volume-name"><code>{v.drive}</code> {v.label}</div>
              <div className="volume-bar" role="meter" aria-valuemin={0} aria-valuemax={100} aria-valuenow={v.pct} aria-label={v.drive}>
                <div className="volume-fill" data-tone={v.pct > 90 ? 'red' : v.pct > 75 ? 'amber' : undefined} style={{ width: `${v.pct}%` }} />
              </div>
              <div className="field-hint">{v.pct.toFixed(1)}% · {t('monitor.free', { free: formatBytes(v.free), total: formatBytes(v.total) })}</div>
            </div>
          ))}
        </Card>
      )}
      {host && (
        <Card title={t('monitor.host')} icon={Server}>
          <p><Activity aria-hidden size={14} /> <strong>{host.hostname}</strong> · {host.os}</p>
          <p className="field-hint">{host.cpuModel} · {t('monitor.cores', { n: host.cpuCount })} · {formatBytes(host.totalMemory)} · {t('monitor.uptime', { days: Math.floor(host.uptime / 86400), hours: Math.floor((host.uptime % 86400) / 3600) })}</p>
        </Card>
      )}
    </>
  );
}
