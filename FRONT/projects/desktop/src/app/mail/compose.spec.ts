import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Editor } from '@tiptap/core';
import { ToastService } from '@tab/ui';

import { ComposeRequest, ShellState } from '../shell/shell-state';
import { testProviders } from '../testing';
import { Compose } from './compose';
import { MAX_MESSAGE_BYTES } from './compose/attachments';
import { Draft, MailStore } from './mail-store';

const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

/** The editor needs layout APIs jsdom lacks; they are only used for scrolling and coordinates. */
function stubLayout(): void {
  const rect = {
    x: 0,
    y: 0,
    top: 0,
    left: 0,
    bottom: 0,
    right: 0,
    width: 0,
    height: 0,
    toJSON: () => ({}),
  };
  Range.prototype.getBoundingClientRect ??= () => rect as DOMRect;
  Range.prototype.getClientRects ??= () =>
    ({
      length: 0,
      item: () => null,
      [Symbol.iterator]: [][Symbol.iterator],
    }) as unknown as DOMRectList;
  document.elementFromPoint ??= () => null;
  (globalThis as { ClipboardEvent?: unknown }).ClipboardEvent ??= class extends Event {
    readonly clipboardData = null;
  };
}

function file(name: string, size: number, type = 'application/pdf'): File {
  const f = new File(['x'], name, { type });
  Object.defineProperty(f, 'size', { value: size });
  return f;
}

function dragEvent(type: string, files: File[] = []): Event {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(event, 'dataTransfer', {
    value: { types: ['Files'], files, dropEffect: 'none' },
  });
  return event;
}

describe('Compose', () => {
  let store: MailStore;
  let shell: ShellState;
  let toasts: ToastService;

  beforeEach(() => {
    stubLayout();
    TestBed.configureTestingModule({ providers: testProviders() });
    store = TestBed.inject(MailStore);
    shell = TestBed.inject(ShellState);
    toasts = TestBed.inject(ToastService);
  });

  afterEach(() => toasts.clear());

  async function open(request: ComposeRequest): Promise<ComponentFixture<Compose>> {
    shell.openCompose(request);
    const fixture = TestBed.createComponent(Compose);
    fixture.componentRef.setInput('request', request);
    fixture.detectChanges();
    await fixture.whenStable();
    // The editor is loaded on demand.
    for (let i = 0; i < 100 && !el(fixture).querySelector('.c-editor'); i++) await settle(20);
    fixture.detectChanges();
    return fixture;
  }

  function el(fixture: ComponentFixture<Compose>): HTMLElement {
    return fixture.nativeElement as HTMLElement;
  }

  function editorOf(fixture: ComponentFixture<Compose>): Editor {
    return (el(fixture).querySelector('.c-editor') as HTMLElement & { editor: Editor }).editor;
  }

  function typeInto(fixture: ComponentFixture<Compose>, selector: string, text: string): void {
    const input = el(fixture).querySelector(selector) as HTMLInputElement;
    input.value = text;
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
  }

  function key(target: Element, key: string, init: KeyboardEventInit = {}): KeyboardEvent {
    const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(event);
    return event;
  }

  it('replies under the quoted original, rendered from the sanitized body', async () => {
    const fixture = await open({
      title: 'Reply',
      accountId: 'work',
      to: 'Ana <ana@example.org>',
      subject: 'Re: Plan',
      quote: {
        header: ['— On Monday, Ana wrote:'],
        body: [
          {
            inlines: [
              { kind: 'text', text: '<b>not bold</b>' },
              { kind: 'blockedLink', text: 'https://evil.example' },
            ],
          },
        ],
      },
    });
    const editor = el(fixture).querySelector('.c-editor')!;
    expect(editor.querySelector('blockquote')?.textContent).toBe(
      '<b>not bold</b>https://evil.example',
    );
    expect(editor.querySelector('blockquote b, blockquote a')).toBeNull();
    expect(el(fixture).querySelector('.rcp')?.textContent).toContain('Ana');
    expect(el(fixture).querySelector('h2')?.textContent).toBe('Reply');
  });

  it('sends HTML from the editor model with its plain-text alternative, Bcc and files', async () => {
    const sent: Draft[] = [];
    vi.spyOn(store, 'send').mockImplementation((d) => {
      sent.push(d);
      return () => undefined;
    });
    const fixture = await open({ title: 'New message', accountId: 'work' });
    typeInto(fixture, '#c-to', 'ana@example.org, ');
    (el(fixture).querySelectorAll('.link-btn')[1] as HTMLButtonElement).click();
    fixture.detectChanges();
    typeInto(fixture, '#c-bcc', 'Boss <boss@example.net>;');
    typeInto(fixture, '#c-subj', 'Numbers');
    editorOf(fixture).commands.setContent('<p>Hello <strong>team</strong></p>');
    el(fixture).dispatchEvent(dragEvent('drop', [file('Informe año.pdf', 2048)]));
    await settle();
    fixture.detectChanges();
    expect(el(fixture).querySelector('.file-name')?.textContent).toBe('Informe año.pdf');
    expect(el(fixture).querySelector('.file-size')?.textContent).toBe('2 KB');

    key(el(fixture).querySelector('.c-editor')!, 'Enter', { ctrlKey: true });
    await settle();
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({
      to: 'ana@example.org',
      bcc: 'Boss <boss@example.net>',
      subject: 'Numbers',
      text: 'Hello team',
      html: '<p>Hello <strong>team</strong></p>',
    });
    expect(sent[0].attachments).toHaveLength(1);
    expect(shell.compose()).toBeNull();
  });

  it('refuses to send without a recipient or with an invalid one', async () => {
    const send = vi.spyOn(store, 'send');
    const fixture = await open({ title: 'New message', accountId: 'work' });
    (el(fixture).querySelector('.c-foot .btn-primary') as HTMLButtonElement).click();
    await settle();
    fixture.detectChanges();
    expect(el(fixture).querySelector('#c-err')?.textContent).toBe('Add at least one recipient.');
    typeInto(fixture, '#c-to', 'not-an-address;');
    expect(el(fixture).querySelector('.rcp.invalid')).not.toBeNull();
    (el(fixture).querySelector('.c-foot .btn-primary') as HTMLButtonElement).click();
    await settle();
    fixture.detectChanges();
    expect(el(fixture).querySelector('#c-err')?.textContent).toContain('is not a valid address');
    expect(send).not.toHaveBeenCalled();
  });

  it('suggests known addresses from local mail', async () => {
    const fixture = await open({ title: 'New message', accountId: 'work' });
    const known = store.messages()[0].from;
    typeInto(fixture, '#c-to', known.email.slice(0, 3));
    const option = el(fixture).querySelector('[role="option"]');
    expect(option?.textContent).toContain(known.email);
    option!.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }));
    fixture.detectChanges();
    expect(el(fixture).querySelector('.rcp')?.textContent).toContain(known.name || known.email);
  });

  it('sanitizes pastes and tells about removed remote images', async () => {
    const fixture = await open({ title: 'New message', accountId: 'work' });
    const editor = editorOf(fixture);
    editor.view.pasteHTML(
      '<p onclick="x()">Hi <b>there</b><img src="https://tracker.example/p.gif" width="1"><img src="https://cdn.example/logo.png"></p>' +
        '<script>alert(1)</script><a href="javascript:alert(1)">bad</a> <a href="https://example.com">good</a>',
    );
    fixture.detectChanges();
    const html = editor.getHTML();
    expect(html).toContain('<strong>there</strong>');
    expect(html).toContain('href="https://example.com"');
    expect(html).not.toMatch(/onclick|script|javascript|tracker|cdn\.example|<img/);
    expect(el(fixture).querySelector('.c-notice')?.textContent).toContain(
      '1 remote image was removed',
    );
  });

  it('formats with keyboard shortcuts and the toolbar', async () => {
    const fixture = await open({ title: 'New message', accountId: 'work' });
    const editor = editorOf(fixture);
    editor.commands.setContent('<p>word</p>');
    editor.commands.selectAll();
    key(el(fixture).querySelector('.c-editor')!, 'b', { ctrlKey: true });
    key(el(fixture).querySelector('.c-editor')!, 'i', { ctrlKey: true });
    fixture.detectChanges();
    expect(editor.getHTML()).toBe('<p><strong><em>word</em></strong></p>');
    expect(el(fixture).querySelector('.tb[aria-pressed="true"]')).not.toBeNull();

    key(el(fixture).querySelector('.c-editor')!, 'k', { ctrlKey: true });
    fixture.detectChanges();
    typeInto(fixture, '#c-link', 'javascript:alert(1)');
    key(el(fixture).querySelector('#c-link')!, 'Enter');
    fixture.detectChanges();
    expect(el(fixture).querySelector('#c-link-err')?.hasAttribute('hidden')).toBe(false);
    typeInto(fixture, '#c-link', 'example.com/page');
    key(el(fixture).querySelector('#c-link')!, 'Enter');
    fixture.detectChanges();
    expect(editor.getHTML()).toContain('href="https://example.com/page"');

    (el(fixture).querySelector('[aria-label^="Clear formatting"]') as HTMLButtonElement).click();
    expect(editor.getHTML()).toBe('<p>word</p>');
  });

  it('shows a drop zone while files are dragged over and enforces the size limit', async () => {
    const stage = vi.spyOn(store, 'stageAttachment');
    const fixture = await open({ title: 'New message', accountId: 'work' });
    el(fixture).dispatchEvent(dragEvent('dragenter'));
    fixture.detectChanges();
    expect(el(fixture).querySelector('.c-drop')).not.toBeNull();
    el(fixture).dispatchEvent(dragEvent('dragleave'));
    fixture.detectChanges();
    expect(el(fixture).querySelector('.c-drop')).toBeNull();

    el(fixture).dispatchEvent(dragEvent('dragenter'));
    el(fixture).dispatchEvent(dragEvent('drop', [file('huge.zip', MAX_MESSAGE_BYTES.imap + 1)]));
    await settle();
    fixture.detectChanges();
    expect(el(fixture).querySelector('.c-drop')).toBeNull();
    expect(stage).not.toHaveBeenCalled();
    expect(toasts.toasts().at(-1)?.message).toBe(
      'huge.zip wasn’t attached: the message would exceed 25 MB.',
    );
  });

  it('reports files the desktop side refuses as risky', async () => {
    vi.spyOn(store, 'stageAttachment').mockRejectedValue({
      code: 'tabMailAttachmentBlocked',
      message: 'blocked',
    });
    const fixture = await open({ title: 'New message', accountId: 'work' });
    await fixture.componentInstance.attach([file('setup.exe', 10)]);
    fixture.detectChanges();
    expect(el(fixture).querySelector('.file')).toBeNull();
    expect(toasts.toasts().at(-1)?.message).toBe(
      'setup.exe wasn’t attached: files of this type can run code on a PC.',
    );
  });

  it('autosaves one draft while writing and restores it with its HTML, Bcc and files', async () => {
    const persist = vi.spyOn(store, 'persistDraft');
    const fixture = await open({ title: 'New message', accountId: 'work' });
    vi.useFakeTimers();
    try {
      typeInto(fixture, '#c-subj', 'Draft one');
      editorOf(fixture).commands.setContent('<p>Some <em>text</em></p>', { emitUpdate: true });
      await vi.advanceTimersByTimeAsync(3000);
      typeInto(fixture, '#c-subj', 'Draft one, edited');
      await vi.advanceTimersByTimeAsync(3000);
    } finally {
      vi.useRealTimers();
    }
    expect(persist).toHaveBeenCalledTimes(2);
    const firstId = await persist.mock.results[0].value;
    expect(persist.mock.calls[1][0].draftId).toBe(firstId);
    const drafts = store
      .messages()
      .filter((m) => m.folder === 'drafts' && m.subject.startsWith('Draft one'));
    expect(drafts).toHaveLength(1);

    await (
      fixture.componentInstance as unknown as { saveAndClose(): Promise<void> }
    ).saveAndClose();
    fixture.destroy();
    const reopened = await open({
      title: 'Draft',
      accountId: 'work',
      subject: 'Draft one, edited',
      draftId: firstId,
    });
    expect(editorOf(reopened).getHTML()).toBe('<p>Some <em>text</em></p>');
  });

  it('keeps the composer open with an error when the draft cannot be saved', async () => {
    vi.spyOn(store, 'persistDraft').mockRejectedValue(new Error('disk full'));
    const fixture = await open({ title: 'New message', accountId: 'work' });
    typeInto(fixture, '#c-subj', 'Keep me');
    await (
      fixture.componentInstance as unknown as { saveAndClose(): Promise<void> }
    ).saveAndClose();
    fixture.detectChanges();
    expect(shell.compose()).not.toBeNull();
    expect(el(fixture).querySelector('#c-err')?.textContent).toContain(
      'The draft couldn’t be saved.',
    );
    expect(toasts.toasts().some((t) => t.message === 'Saved to Drafts')).toBe(false);
  });

  it('sends a reply in the original thread, also after reopening its draft', async () => {
    const sent: Draft[] = [];
    vi.spyOn(store, 'send').mockImplementation((d) => {
      sent.push(d);
      return () => undefined;
    });
    const replyTo = { messageId: 'm42', kind: 'replyAll' as const };
    const fixture = await open({
      title: 'Reply all',
      accountId: 'work',
      to: 'ana@example.org',
      subject: 'Re: Plan',
      replyTo,
    });
    await (
      fixture.componentInstance as unknown as { saveAndClose(): Promise<void> }
    ).saveAndClose();
    fixture.destroy();
    const draft = store.messages().find((m) => m.folder === 'drafts' && m.subject === 'Re: Plan')!;
    expect((await store.draftContent(draft.id)).replyTo).toEqual(replyTo);

    const reopened = await open({
      title: 'Draft',
      accountId: 'work',
      to: 'ana@example.org',
      subject: 'Re: Plan',
      draftId: draft.id,
    });
    key(el(reopened).querySelector('.c-editor')!, 'Enter', { ctrlKey: true });
    await settle();
    expect(sent).toHaveLength(1);
    expect(sent[0].replyTo).toEqual(replyTo);
  });

  it('asks before closing with Esc, and closes an empty message at once', async () => {
    const fixture = await open({ title: 'New message', accountId: 'work' });
    typeInto(fixture, '#c-subj', 'Hello');
    key(el(fixture), 'Escape');
    fixture.detectChanges();
    expect(el(fixture).querySelector('.c-confirm')?.textContent).toContain(
      'Save this message as a draft?',
    );
    key(el(fixture), 'Escape');
    fixture.detectChanges();
    expect(el(fixture).querySelector('.c-confirm')).toBeNull();
    fixture.destroy();

    const empty = await open({ title: 'New message', accountId: 'work' });
    key(el(empty), 'Escape');
    await settle();
    expect(shell.compose()).toBeNull();
  });

  it('includes the original attachments of a forward on request', async () => {
    const original = store.messages().find((m) => m.attachments.some((a) => !a.blockedReason))!;
    const fixture = await open({
      title: 'Forward',
      accountId: original.accountId,
      subject: `Fwd: ${original.subject}`,
      quote: { header: ['— Forwarded message —'], body: original.body },
      forwardOf: { messageId: original.id, attachments: 1 },
    });
    const include = el(fixture).querySelector('.c-files .link-btn') as HTMLButtonElement;
    expect(include.textContent).toContain('Include the original attachment');
    include.click();
    await settle();
    fixture.detectChanges();
    expect(el(fixture).querySelectorAll('.file').length).toBeGreaterThan(0);
    expect(el(fixture).querySelector('.c-files .link-btn')).toBeNull();
  });

  it('maximizes over the stage', async () => {
    const fixture = await open({ title: 'New message', accountId: 'work' });
    (el(fixture).querySelector('[aria-label="Maximize"]') as HTMLButtonElement).click();
    fixture.detectChanges();
    expect(el(fixture).classList).toContain('maximized');
  });
});
