import { ServiceCard } from './ServiceCard';
import { UpdateCard } from './UpdateCard';
import { WindowCard } from './WindowCard';

export function SettingsPage() {
  return (
    <>
      <WindowCard />
      <ServiceCard />
      <UpdateCard />
    </>
  );
}
