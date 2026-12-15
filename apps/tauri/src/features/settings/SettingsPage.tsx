import { ServiceCard } from './ServiceCard';
import { UpdateCard } from './UpdateCard';
import { WebAccessCard } from './WebAccessCard';
import { WindowCard } from './WindowCard';

export function SettingsPage() {
  return (
    <>
      <WindowCard />
      <ServiceCard />
      <WebAccessCard />
      <UpdateCard />
    </>
  );
}
