import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { NavigationContext } from '../app/navigation';
import { CalendarPage } from '../features/calendar/CalendarPage';
import { dayKey, shiftAnchor, viewRange } from '../features/calendar/range';
import { ROUTES } from '../app/routes';

describe('contas de data do calendário', () => {
  it('mês tem 6 semanas a partir do domingo', () => {
    const { from, to } = viewRange('month', new Date(2026, 11, 15));
    expect(from.getDay()).toBe(0);
    expect(dayKey(from)).toBe('2026-11-29');
    expect(dayKey(to)).toBe('2027-01-09');
  });

  it('semana de domingo a sábado; agenda olha 14 dias à frente', () => {
    expect(viewRange('week', new Date(2026, 11, 15)).from.getDate()).toBe(13);
    const a = viewRange('agenda', new Date(2026, 11, 15, 18, 30));
    expect([dayKey(a.from), dayKey(a.to)]).toEqual(['2026-12-15', '2026-12-28']);
  });

  it('avançar o mês cai no dia 1 (31/jan + 1 mês não pula fevereiro)', () => {
    expect(dayKey(shiftAnchor('month', new Date(2027, 0, 31), 1))).toBe('2027-02-01');
    expect(dayKey(shiftAnchor('week', new Date(2026, 11, 15), -1))).toBe('2026-12-08');
  });

  it('a tela está no menu', () => {
    expect(ROUTES.some((r) => r.id === 'calendar')).toBe(true);
  });
});

describe('CalendarPage (backend de prévia)', () => {
  afterEach(cleanup);

  it('mostra passado e futuro, filtra por tipo e leva à tela do item', async () => {
    localStorage.setItem('kyrios.lang', 'pt-BR');
    const navigate = vi.fn();
    render(<I18nProvider><NavigationContext.Provider value={navigate}><CalendarPage /></NavigationContext.Provider></I18nProvider>);
    fireEvent.click(screen.getByText('Agenda'));
    // Backup diário às 02:00 aparece projetado nos próximos dias.
    const chips = await screen.findAllByRole('button', { name: /^Abrir ERP produção/ }, { timeout: 3000 });
    expect(chips.length).toBeGreaterThan(5);
    fireEvent.click(chips[0]);
    expect(navigate).toHaveBeenCalledWith('backup');

    fireEvent.click(screen.getByRole('button', { name: 'Backups', pressed: true }));
    expect(screen.queryAllByRole('button', { name: /^Abrir ERP produção/ })).toHaveLength(0);
    expect(screen.getAllByRole('button', { name: /^Abrir Limpeza de temporários/ }).length).toBeGreaterThan(0);
  });

  it('carga por hora tem 24 barras', async () => {
    render(<I18nProvider><CalendarPage /></I18nProvider>);
    fireEvent.click(screen.getByText('Carga por hora'));
    const list = await screen.findByRole('list', {}, { timeout: 3000 });
    expect(within(list).getAllByRole('listitem')).toHaveLength(24);
  });
});
