import { ServiceCard } from './ServiceCard';
import { UpdateCard } from './UpdateCard';
import { ToolsCard } from './ToolsCard';
import { WebAccessCard } from './WebAccessCard';
import { WindowCard } from './WindowCard';

export function SettingsPage() {
  return (
    <>
      <WindowCard />
      <ServiceCard />
      <ToolsCard />
      <WebAccessCard />
      <UpdateCard />
    </>
  );
}
