import { TestBed } from '@angular/core/testing';

import { setUp, testProviders } from '../testing';
import { moveTargets } from './mail-queries';
import { MailStore } from './mail-store';
import { MovePicker } from './move-picker';

const t = (key: string) => key.replace('mail.folder.', '');

describe('move targets', () => {
  it('offers every folder of one account, nested ones by path, not the current one', () => {
    const store = setUp();
    const id = store.messages().find((m) => m.accountId === 'work' && m.folder === 'inbox')!.id;
    const { targets, mixed } = moveTargets([id], store.messages(), store.folders(), t);
    expect(mixed).toBe(false);
    expect(targets.map((x) => x.label)).toEqual(['sent', 'drafts', 'archive', 'spam', 'trash', 'Clients › Acme', 'Projects', 'Projects › Alpha']);
    expect(targets.find((x) => x.label === 'Projects › Alpha')!.key).toBe('f2');
  });

  it('offers only role folders for messages of several accounts', () => {
    const store = setUp();
    const work = store.messages().find((m) => m.accountId === 'work')!.id;
    const personal = store.messages().find((m) => m.accountId === 'personal')!.id;
    const { targets, mixed } = moveTargets([work, personal], store.messages(), store.folders(), t);
    expect(mixed).toBe(true);
    expect(targets.every((x) => !x.key.startsWith('f'))).toBe(true);
  });
});

describe('MovePicker', () => {
  async function render(pick: (store: MailStore) => string[]) {
    TestBed.configureTestingModule({ imports: [MovePicker], providers: testProviders() });
    const store = TestBed.inject(MailStore);
    const ids = pick(store);
    const fixture = TestBed.createComponent(MovePicker);
    fixture.componentRef.setInput('ids', ids);
    const closed: boolean[] = [];
    fixture.componentInstance.closed.subscribe((moved) => closed.push(moved));
    fixture.detectChanges();
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const input = el.querySelector('input')!;
    const type = async (text: string) => {
      input.value = text;
      input.dispatchEvent(new Event('input'));
      fixture.detectChanges();
      await fixture.whenStable();
    };
    const key = async (k: string) => {
      input.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
      fixture.detectChanges();
      await fixture.whenStable();
    };
    const options = () => [...el.querySelectorAll('[role="option"]')].map((o) => o.textContent?.trim());
    return { store, ids, el, input, type, key, options, closed };
  }

  const workInbox = (store: MailStore) => [store.messages().find((m) => m.accountId === 'work' && m.folder === 'inbox')!.id];

  it('filters, highlights and moves with the keyboard', async () => {
    const { store, ids, input, type, key, options, closed } = await render(workInbox);
    await type('alp');
    expect(options()).toEqual(['Projects › Alpha']);
    expect(input.getAttribute('aria-activedescendant')).toContain('f2');
    await key('Enter');
    expect(closed).toEqual([true]);
    expect(store.messages().find((m) => m.id === ids[0])!.folder).toBe('f2');
  });

  it('says when nothing matches and closes on Escape', async () => {
    const { el, type, key, closed } = await render(workInbox);
    await type('zzz');
    expect(el.querySelector('.none')?.textContent).toContain('No folder matches');
    await key('Escape');
    expect(closed).toEqual([false]);
  });
});
