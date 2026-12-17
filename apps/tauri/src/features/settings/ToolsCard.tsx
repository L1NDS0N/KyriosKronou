import { Wrench } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api } from '../../api/client';
import type { BackupTools, ToolConfig } from '../../api/types';
import { Button, Callout, Card, Field, Input } from '../../components/ui';
import { useAsync } from '../../hooks/useAsync';
import { useI18n } from '../../i18n';
import { errorText } from '../../lib/format';

const FIELDS = ['mysqldump', 'sqlpackage', 'sevenZip'] as const;

/** Caminho do mysqldump, SqlPackage e 7-Zip (era o `set-mysqldump-path`).
 *  Mostra o que está em uso de fato, para o usuário ver se a busca automática
 *  achou a ferramenta antes de precisar dela num backup. */
export function ToolsCard() {
  const { t } = useI18n();
  const config = useAsync(() => api.backups.toolConfig());
  const [form, setForm] = useState<ToolConfig | null>(null);
  const [inUse, setInUse] = useState<BackupTools | null>(null);
  const [msg, setMsg] = useState<{ error: boolean; text: string } | null>(null);

  useEffect(() => { if (config.data) setForm(config.data); }, [config.data]);
  useEffect(() => { void api.backups.tools().then(setInUse).catch(() => undefined); }, []);

  const save = async () => {
    if (!form) return;
    setMsg(null);
    try {
      setInUse(await api.backups.setToolConfig(form));
      setMsg({ error: false, text: t('settings.tools.saved') });
      void config.reload();
    } catch (e) {
      setMsg({ error: true, text: errorText(t, e) });
    }
  };

  return (
    <Card title={t('settings.tools.title')} icon={Wrench}>
      {msg && <Callout tone={msg.error ? 'red' : undefined}>{msg.text}</Callout>}
      {form && (
        <>
          {FIELDS.map((f) => {
            const found = inUse?.[f];
            return (
              <Field key={f} label={t(`settings.tools.${f}`)} hint={found ? t('settings.tools.found', { 0: found }) : t('settings.tools.notFound')}>
                {(id, d) => <Input id={id} aria-describedby={d} value={form[f]} placeholder={t('settings.tools.hint')} onChange={(e) => setForm({ ...form, [f]: e.target.value })} />}
              </Field>
            );
          })}
          <Button variant="primary" onClick={() => void save()}>{t('settings.tools.save')}</Button>
        </>
      )}
    </Card>
  );
}
