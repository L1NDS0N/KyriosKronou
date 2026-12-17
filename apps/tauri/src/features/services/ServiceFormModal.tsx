import { useState } from 'react';
import { Server } from 'lucide-react';
import { api, isWeb } from '../../api/client';
import type { NssmParams, NssmService, NssmStartup } from '../../api/types';
import { Button, Callout, Field, Input, Modal, Select } from '../../components/ui';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

const STARTUP: NssmStartup[] = ['automatic', 'delayed', 'manual', 'disabled'];
const EMPTY: NssmParams = { application: '', parameters: '', directory: '', displayName: '', description: '', stdout: '', stderr: '', startup: 'automatic' };

interface Props { service?: NssmService; onClose(): void; onSaved(): void }

export function ServiceFormModal({ service, onClose, onSaved }: Props) {
  const { t } = useI18n();
  const [name, setName] = useState(service?.name ?? '');
  const [p, setP] = useState<NssmParams>(service ? { ...service.params, startup: service.params.startup ?? 'automatic' } : EMPTY);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const text = (k: keyof NssmParams, label: string, hint?: string, placeholder?: string) => (
    <Field label={label} hint={hint}>{(id) => <Input id={id} value={(p[k] as string) ?? ''} placeholder={placeholder} onChange={(e) => setP({ ...p, [k]: e.target.value })} />}</Field>
  );

  const save = async () => {
    setError(null);
    setSaving(true);
    try {
      await api.nssm.apply({ op: service ? 'update' : 'install', name: name.trim(), params: p });
      onSaved();
    } catch (e) { setError(errorText(t, e)); } finally { setSaving(false); }
  };

  return (
    <Modal title={service ? t('services.editTitle', { name: service.name }) : t('services.new')} icon={Server} size="wide" onClose={onClose}
      footer={<><Button onClick={onClose}>{t('common.cancel')}</Button><Button variant="primary" disabled={saving || !name.trim() || !p.application.trim()} onClick={() => void save()}>{t('common.save')}</Button></>}>
      {error && <Callout tone="red">{error}</Callout>}
      <Field label={t('services.name')} hint={t('services.nameHint')}>{(id) => <Input id={id} value={name} disabled={!!service} placeholder="nginx" onChange={(e) => setName(e.target.value)} />}</Field>
      {text('application', t('services.application'), t('services.applicationHint'), 'C:\\nginx\\nginx.exe')}
      {text('parameters', t('services.parameters'), t('services.parametersHint'))}
      {text('directory', t('services.directory'))}
      {text('displayName', t('services.displayName'))}
      {text('description', t('services.description'))}
      <Field label={t('services.startupType')}>{(id) => <Select id={id} value={p.startup ?? 'automatic'} options={STARTUP.map((v) => ({ value: v, label: t(`services.startup.${v}`) }))} onChange={(startup) => setP({ ...p, startup })} />}</Field>
      {text('stdout', t('services.stdout'), undefined, 'C:\\logs\\servico.log')}
      {text('stderr', t('services.stderr'))}
      <p className="field-hint">{t(isWeb ? 'services.webHint' : 'services.uacHint')}</p>
    </Modal>
  );
}
