import { useSyncExternalStore } from 'react';
import { api } from '../../api/client';
import type { RunSummary } from '../../api/types';

// Execuções em andamento, lidas do banco. Uma consulta só, por mais telas que
// mostrem selo de "executando": a barra de status e as listas assinam o mesmo
// laço. Polling, e não só evento, porque quem executa pode ser o serviço —
// outro processo, que não emite evento para esta janela.
export const POLL_MS = 2000;

let runs: RunSummary[] = [];
// Na web, conta sem `runs:view` não consulta: cada 403 iria para a auditoria
// a cada 2 s, e a resposta seria sempre a mesma.
let allowed = true;

/** Chamado pela raiz web com os escopos da sessão, antes de montar as telas. */
export function setRunsAllowed(yes: boolean) {
  allowed = yes;
  if (!yes && runs.length) {
    runs = [];
    listeners.forEach((l) => l());
  }
}
let timer: number | undefined;
const listeners = new Set<() => void>();

async function poll() {
  if (!allowed || (typeof document !== 'undefined' && document.visibilityState === 'hidden')) return;
  try {
    const next = await api.runs.active();
    if (JSON.stringify(next) !== JSON.stringify(runs)) {
      runs = next;
      listeners.forEach((l) => l());
    }
  } catch {
    // Informativo: uma leitura falha não pode derrubar a tela.
  }
}

/** Relê já (ex.: logo depois de "executar agora"). */
export function refreshRuns() {
  void poll();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) {
    void poll();
    timer = window.setInterval(() => void poll(), POLL_MS);
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      window.clearInterval(timer);
      timer = undefined;
    }
  };
}

export function useActiveRuns(): RunSummary[] {
  return useSyncExternalStore(subscribe, () => runs);
}

/** Execução em curso de uma tarefa ou perfil. */
export function useRunFor(targetId: string): RunSummary | undefined {
  return useActiveRuns().find((r) => r.targetId === targetId);
}

/** Só para testes. */
export function resetRunsStore() {
  runs = [];
  allowed = true;
  listeners.clear();
  window.clearInterval(timer);
  timer = undefined;
}
