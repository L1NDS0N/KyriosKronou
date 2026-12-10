import { useEffect, useRef } from 'react';
import { EVENTS, onEvent } from '../../api/client';
import type { HistoryEntry } from '../../api/types';

/** Chama `handler` sempre que uma execução termina (agendada ou manual). */
export function useRunFinished(handler: (entry: HistoryEntry) => void) {
  const ref = useRef(handler);
  ref.current = handler;
  useEffect(() => {
    const off = onEvent<HistoryEntry>(EVENTS.runFinished, (e) => ref.current(e));
    return () => { void off.then((f) => f()); };
  }, []);
}
