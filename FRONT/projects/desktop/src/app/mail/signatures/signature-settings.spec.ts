import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Editor } from '@tiptap/core';
import { ToastService } from '@tab/ui';

import { I18n } from '../../i18n';
import { testProviders } from '../../testing';
import { MailStore } from '../mail-store';
import { SignatureSettings } from './signature-settings';

const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

/** The editor needs layout APIs jsdom lacks; they are only used for scrolling and coordinates. */
function stubLayout(): void {
  const rect = { x: 0, y: 0, top: 0, left: 0, bottom: 0, right: 0, width: 0, height: 0 };
  Range.prototype.getBoundingClientRect ??= () => ({ ...rect, toJSON: () => ({}) }) as DOMRect;
  Range.prototype.getClientRects ??= () =>
    ({
      length: 0,
      item: () => null,
      [Symbol.iterator]: [][Symbol.iterator],
    }) as unknown as DOMRectList;
  document.elementFromPoint ??= () => null;
}

describe('SignatureSettings', () => {
  let store: MailStore;
  let toasts: ToastService;

  beforeEach(() => {
    stubLayout();
    TestBed.configureTestingModule({ providers: testProviders() });
    store = TestBed.inject(MailStore);
    toasts = TestBed.inject(ToastService);
  });

  afterEach(() => toasts.clear());

  async function render(): Promise<ComponentFixture<SignatureSettings>> {
    const fixture = TestBed.createComponent(SignatureSettings);
    fixture.detectChanges();
    await fixture.whenStable();
    return fixture;
  }

  const el = (f: ComponentFixture<SignatureSettings>) => f.nativeElement as HTMLElement;

  function group(f: ComponentFixture<SignatureSettings>, accountLabel: string): HTMLElement {
    return Array.from(el(f).querySelectorAll<HTMLElement>('.sig-acct')).find((g) =>
      g.querySelector('h4')?.textContent?.startsWith(accountLabel),
    )!;
  }

  function button(root: HTMLElement, text: string): HTMLButtonElement {
    return Array.from(root.querySelectorAll<HTMLButtonElement>('button')).find(
      (b) => b.textContent?.trim() === text || b.getAttribute('aria-label') === text,
    )!;
  }

  async function editorIn(f: ComponentFixture<SignatureSettings>): Promise<Editor> {
    for (let i = 0; i < 100 && !el(f).querySelector('.sig-editor .c-editor'); i++) await settle(20);
    f.detectChanges();
    return (el(f).querySelector('.sig-editor .c-editor') as HTMLElement & { editor: Editor })
      .editor;
  }

  function typeName(f: ComponentFixture<SignatureSettings>, name: string): void {
    const input = el(f).querySelector('.sig-panel input[type="text"]') as HTMLInputElement;
    input.value = name;
    input.dispatchEvent(new Event('input'));
    f.detectChanges();
  }

  it('creates, renames and deletes signatures per account', async () => {
    const f = await render();
    const work = group(f, 'Work');
    expect(work.textContent).toContain('No signatures for this account yet.');

    button(work, 'New signature').click();
    f.detectChanges();
    const editor = await editorIn(f);
    editor.commands.setContent('<p><strong>Ana</strong> Example</p><script>alert(1)</script>');
    typeName(f, 'Work');
    button(el(f), 'Save signature').click();
    await settle();
    f.detectChanges();
    const saved = store.signatures().signatures;
    expect(saved).toHaveLength(1);
    expect(saved[0]).toEqual(
      expect.objectContaining({
        accountId: 'work',
        name: 'Work',
        html: '<p><strong>Ana</strong> Example</p>',
      }),
    );
    expect(el(f).querySelector('.sig-panel')).toBeNull();

    // Rename through Edit.
    button(group(f, 'Work'), 'Edit Work').click();
    f.detectChanges();
    expect((await editorIn(f)).getHTML()).toBe('<p><strong>Ana</strong> Example</p>');
    typeName(f, 'Office');
    button(el(f), 'Save signature').click();
    await settle();
    f.detectChanges();
    expect(store.signatures().signatures.map((s) => s.name)).toEqual(['Office']);

    // Delete asks first.
    button(group(f, 'Work'), 'Delete Office').click();
    f.detectChanges();
    button(group(f, 'Work'), 'Delete?').click();
    await settle();
    f.detectChanges();
    expect(store.signatures().signatures).toEqual([]);
  });

  it('needs a name, and Escape cancels from the keyboard', async () => {
    const f = await render();
    button(group(f, 'Personal'), 'New signature').click();
    f.detectChanges();
    await editorIn(f);
    button(el(f), 'Save signature').click();
    await settle();
    f.detectChanges();
    expect(el(f).querySelector('[role="alert"]')?.textContent).toContain(
      'Give the signature a name.',
    );
    const panel = el(f).querySelector('.sig-panel') as HTMLElement;
    panel.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }),
    );
    f.detectChanges();
    expect(el(f).querySelector('.sig-panel')).toBeNull();
    expect(store.signatures().signatures).toEqual([]);
  });

  it('Ctrl+Enter saves, and the defaults are chosen per account', async () => {
    const f = await render();
    button(group(f, 'Work'), 'New signature').click();
    f.detectChanges();
    await editorIn(f);
    typeName(f, 'Long');
    const panel = el(f).querySelector('.sig-panel') as HTMLElement;
    panel.dispatchEvent(
      new KeyboardEvent('keydown', {
        key: 'Enter',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      }),
    );
    await settle();
    f.detectChanges();
    const [long] = store.signatures().signatures;
    expect(long.name).toBe('Long');

    const [forNew, forReply] = Array.from(group(f, 'Work').querySelectorAll('select'));
    forNew.value = long.id;
    forNew.dispatchEvent(new Event('change'));
    await settle();
    expect(store.signatures().defaults).toEqual([
      { accountId: 'work', newId: long.id, replyId: null },
    ]);
    expect(forReply.value).toBe('');
    // Deleting it clears the default.
    await store.deleteSignature(long.id);
    expect(store.signatures().defaults[0].newId).toBeNull();
  });

  it('speaks Spanish', async () => {
    TestBed.inject(I18n).setPreference('es');
    const f = await render();
    expect(group(f, 'Work').textContent).toContain('Esta cuenta aún no tiene firmas.');
    expect(button(group(f, 'Work'), 'Nueva firma')).toBeTruthy();
  });
});
