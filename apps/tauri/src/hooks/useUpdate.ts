import { useEffect, useState } from 'react';
import { api, EVENTS } from '../api/client';
import type { UpdateState } from '../api/types';
import { useEvent } from './useEvent';

/** Estado da atualização, ao vivo pelo evento do backend. */
export function useUpdate() {
  const [state, setState] = useState<UpdateState | null>(null);
  useEffect(() => { void api.update.state().then(setState, () => undefined); }, []);
  useEvent<UpdateState>(EVENTS.updateState, setState);
  return [state, setState] as const;
}
