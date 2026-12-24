import type { ServiceAccount } from '../api/types';
import { createContext, useContext } from 'react';

// Telas pedem para abrir outra (o calendário leva ao item clicado) sem
// importar `routes.ts`, que importa as próprias telas.
export const NavigationContext = createContext<(routeId: string) => void>(() => {});

export const useNavigate = () => useContext(NavigationContext);

/** Conta do Windows na janela pelo serviço; `undefined` fora dela (pode tudo). */
export const AccountContext = createContext<ServiceAccount | undefined>(undefined);
