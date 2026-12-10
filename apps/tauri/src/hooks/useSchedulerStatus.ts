import { useEffect } from 'react';
import { api, EVENTS, onEvent } from '../api/client';
import { useAsync } from './useAsync';

/** Quem executa as tarefas agora. Relê no aviso de troca do lease e a cada
 *  tique (o serviço pode cair sem avisar a janela). */
export function useSchedulerStatus() {
  const state = useAsync(() => api.scheduler.status());
  const { reload } = state;
  useEffect(() => {
    const timer = setInterval(() => void reload(), 15_000);
    const off = onEvent(EVENTS.ownership, () => void reload());
    return () => { clearInterval(timer); void off.then((f) => f()); };
  }, [reload]);
  return state;
}
