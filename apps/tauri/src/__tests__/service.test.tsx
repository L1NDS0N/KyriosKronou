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
