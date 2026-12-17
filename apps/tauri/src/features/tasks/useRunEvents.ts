import { EVENTS } from '../../api/client';
import type { HistoryEntry } from '../../api/types';
import { useEvent } from '../../hooks/useEvent';

/** Chama `handler` sempre que uma execução termina (agendada ou manual). */
export function useRunFinished(handler: (entry: HistoryEntry) => void) {
  useEvent(EVENTS.runFinished, handler);
}
