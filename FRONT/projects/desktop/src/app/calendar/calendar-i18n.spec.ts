import { TestBed } from '@angular/core/testing';
import { ToastService } from '@tab/ui';

import { I18n, LANGUAGE_STORAGE_KEY } from '../i18n';
import { setUp } from '../testing';
import { CalendarActions } from './calendar-actions';
import { CalendarPage } from './calendar-page';
import { CalendarStore } from './calendar-store';
import { CalendarView } from './calendar-view';
import { EventEditor } from './event-editor';
import { MiniMonth } from './mini-month';
import { MonthGrid } from './month-grid';
import { parseRRule, describeRule, expandEvent } from './recurrence';

const text = (el: HTMLElement, selector: string) => [...el.querySelectorAll(selector)].map((e) => e.textContent!.trim());

describe('calendar in Spanish', () => {
  let i18n: I18n;
  let view: CalendarView;

  beforeEach(() => {
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    setUp();
    i18n = TestBed.inject(I18n);
    view = TestBed.inject(CalendarView);
    view.goTo('2026-11-18');
  });

  afterEach(() => {
    TestBed.inject(ToastService).clear();
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
  });

  it('shows Spanish weekday letters and month name in the mini-month, and follows a switch back', async () => {
    const fixture = TestBed.createComponent(MiniMonth);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(text(root, '.wd')).toEqual(['M', 'T', 'W', 'T', 'F', 'S', 'S']);
    expect(root.querySelector('.mm-title')!.textContent).toBe('November 2026');

    i18n.setPreference('es');
    await fixture.whenStable();
    expect(text(root, '.wd')).toEqual(['L', 'M', 'X', 'J', 'V', 'S', 'D']);
    expect(root.querySelector('.mm-title')!.textContent).toBe('Noviembre de 2026');
    expect(root.querySelector('.mm-head button')!.getAttribute('aria-label')).toBe('Mes anterior');

    i18n.setPreference('en');
    await fixture.whenStable();
    expect(root.querySelector('.mm-title')!.textContent).toBe('November 2026');
  });

  it('labels the view switch and navigation in Spanish', async () => {
    i18n.setPreference('es');
    const fixture = TestBed.createComponent(CalendarPage);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(text(root, '.ftabs .ftab')).toEqual(['Día', 'Semana laboral', 'Semana', 'Mes', 'Agenda']);
    expect(root.querySelector('.ftabs')!.getAttribute('aria-label')).toBe('Vistas del calendario');
    expect(root.textContent).toContain('Hoy');
    expect(root.textContent).toContain('Evento nuevo');

    view.setView('month');
    await fixture.whenStable();
    expect(root.querySelector('#cal-title')!.textContent).toBe('Noviembre de 2026');
  });

  it('shows Spanish weekday headers in the month view', async () => {
    i18n.setPreference('es');
    view.setView('month');
    const fixture = TestBed.createComponent(MonthGrid);
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(text(root, '.mg-head span')[0]).toMatch(/^lun/);
    expect(root.querySelector('.dn')!.getAttribute('aria-label')).toMatch(/^Abrir lunes, 26 de octubre/);
  });

  it('renders the event editor and its validation errors in Spanish', async () => {
    i18n.setPreference('es');
    const fixture = TestBed.createComponent(EventEditor);
    fixture.componentRef.setInput('request', { mode: 'create', start: '2026-11-18T10:00', end: '2026-11-18T09:00', allDay: false });
    await fixture.whenStable();
    const root = fixture.nativeElement as HTMLElement;
    expect(root.querySelector('#ev-title')!.textContent).toBe('Evento nuevo');
    expect(root.querySelector<HTMLInputElement>('#ev-name')!.placeholder).toBe('Añada un título');
    expect(text(root, '#ev-rem option')).toContain('15 minutos antes');

    root.querySelector<HTMLButtonElement>('.c-foot .btn-primary')!.click();
    await fixture.whenStable();
    expect(root.querySelector('.err')!.textContent!.trim()).toBe('El evento debe terminar después de empezar.');
    i18n.setPreference('en');
    await fixture.whenStable();
    expect(root.querySelector('.err')!.textContent!.trim()).toBe('The event must end after it starts.');
  });

  it('describes recurrence and shows toasts in Spanish', () => {
    i18n.setPreference('es');
    expect(describeRule(parseRRule('FREQ=WEEKLY;COUNT=3'), i18n)).toBe('Cada semana, 3 veces');
    expect(describeRule(parseRRule('FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR'), i18n)).toBe('Cada día laborable');
    expect(describeRule(parseRRule('FREQ=MONTHLY;INTERVAL=2'), i18n)).toBe('Cada 2 meses');

    const store = TestBed.inject(CalendarStore);
    const single = store.events().find((e) => !e.rrule && !e.allDay)!;
    const [occurrence] = expandEvent(single, new Date(0), new Date(Date.UTC(2100, 0)), view.displayTz());
    TestBed.inject(CalendarActions).delete(occurrence!);
    expect(TestBed.inject(ToastService).toasts().at(-1)!.message).toBe('Evento eliminado');
  });
});
