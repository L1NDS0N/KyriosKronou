import { useContext } from 'react';
import { AccountContext } from '../../app/navigation';
import { ServiceCard } from './ServiceCard';
import { UpdateCard } from './UpdateCard';
import { ToolsCard } from './ToolsCard';
import { WebAccessCard } from './WebAccessCard';
import { WindowCard } from './WindowCard';

export function SettingsPage() {
  // Pelo serviço, ferramentas de backup e acesso web são de quem pode tudo.
  const full = useContext(AccountContext)?.full ?? true;
  return (
    <>
      <WindowCard />
      <ServiceCard />
      {full && <ToolsCard />}
      {full && <WebAccessCard />}
      <UpdateCard />
    </>
  );
}
