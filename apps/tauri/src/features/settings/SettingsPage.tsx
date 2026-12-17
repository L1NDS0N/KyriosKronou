import { ServiceCard } from './ServiceCard';
import { UpdateCard } from './UpdateCard';
import { WindowCard } from './WindowCard';
import { WebAccessCard } from './WebAccessCard';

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
