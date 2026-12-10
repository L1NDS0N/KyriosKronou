import { useEffect, useRef } from 'react';
import { onEvent } from '../api/client';

/** Assina um evento do backend enquanto o componente existir. O handler
 *  mais recente é sempre o chamado, sem reassinar a cada render. */
export function useEvent<T>(name: string, handler: (payload: T) => void) {
  const ref = useRef(handler);
  ref.current = handler;
  useEffect(() => {
    const off = onEvent<T>(name, (p) => ref.current(p));
    return () => { void off.then((f) => f()); };
  }, [name]);
}
