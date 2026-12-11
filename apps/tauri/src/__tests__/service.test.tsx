import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { ServiceCard } from '../features/settings/ServiceCard';
import { SchedulerPill } from '../components/layout/SchedulerPill';

describe('serviço (backend de prévia)', () => {
  afterEach(cleanup);

  it('instalar leva a "Em execução" e a janela passa a dizer que o serviço executa', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><SchedulerPill /><ServiceCard /></I18nProvider>);
    expect(await screen.findByText('Não instalado')).toBeTruthy();
    expect(await screen.findByText('Agendador ativo nesta janela')).toBeTruthy();

    fireEvent.click(screen.getByText('Instalar serviço'));
    expect(await screen.findByText('Em execução')).toBeTruthy();
    expect(screen.getByText('Parar')).toBeTruthy();

    cleanup();
    render(<I18nProvider><SchedulerPill /></I18nProvider>);
    expect(await screen.findByText('Executando pelo serviço')).toBeTruthy();
  });
});

import { LegacyNotice } from '../features/dashboard/LegacyNotice';

describe('aviso da versão anterior', () => {
  afterEach(cleanup);
  it('diz o que veio e o que ainda não roda', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    render(<I18nProvider><LegacyNotice /></I18nProvider>);
    expect(await screen.findByText(/3 tarefas e 4 execuções/)).toBeTruthy();
    expect(screen.getByText(/1 perfis de sincronismo e 0 de retenção/)).toBeTruthy();
    expect(screen.getByText(/2 perfis de backup e 14 execuções/)).toBeTruthy();
    expect(screen.getByText(/Destinos de upload importados em: ERP produção/)).toBeTruthy();
    expect(screen.getByText(/NSSM\): Relatório semanal/)).toBeTruthy();
  });
});
