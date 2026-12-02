import { TestBed } from '@angular/core/testing';

import { I18n, LANGUAGE_STORAGE_KEY } from '../i18n';
import { setUp } from '../testing';
import { FindingView } from './finding-view';
import { MailStore } from './mail-store';
import { MailboxView } from './mailbox-view';
import { MessageList } from './message-list';
import { Message } from './models';
import { ReadingSheet } from './reading-sheet';
import { Finding, SecurityAssessment } from './security';
import { SecurityHud } from './security-hud';

const LOOKALIKE: Finding = {
  kind: 'lookalikeDomain',
  severity: 'warning',
  domain: 'exаmple-bank.com',
  imitates: 'example-bank.com',
  substitutions: [{ found: 'а', imitates: 'a', script: 'Cyrillic' }],
};
const LINK: Finding = { kind: 'linkMismatch', severity: 'warning', shownUrl: 'a.example.org', actualUrl: 'b.example.net' };
const HIDDEN: Finding = { kind: 'hiddenText', severity: 'warning', technique: 'whiteOnWhite', wordCount: 1, invisibleCharacters: 0 };
const ATTACHMENT: Finding = {
  kind: 'riskyAttachment',
  severity: 'critical',
  fileName: 'invoice.pdf.exe',
  actualExtension: 'exe',
  actualType: 'Windows program',
  disguisedAs: 'PDF',
};
const UNKNOWN_TYPE: Finding = { ...ATTACHMENT, actualType: 'Something new', disguisedAs: '' } as Finding;
const UNICODE: Finding = { kind: 'invisibleUnicode', severity: 'warning', category: 'bidi', count: 2 };
const AUTH_FAILED: Finding = { kind: 'trustedSenderAuthFailed', severity: 'critical', failed: ['spf', 'dmarc'] };
const REPLY_TO: Finding = {
  kind: 'senderMismatch',
  severity: 'warning',
  reason: 'replyToMismatch',
  shown: 'help@example.com',
  actual: 'collect@example.net',
};

describe('mail in English and Spanish', () => {
  let i18n: I18n;

  beforeEach(() => {
    localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    setUp();
    i18n = TestBed.inject(I18n);
  });

  afterEach(() => localStorage.removeItem(LANGUAGE_STORAGE_KEY));

  async function renderFinding(finding: Finding) {
    const fixture = TestBed.createComponent(FindingView);
    fixture.componentRef.setInput('finding', finding);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const text = () => el.textContent!.replace(/\s+/g, ' ');
    return { fixture, el, text };
  }

  async function switchTo(language: 'en' | 'es', fixture: { whenStable(): Promise<unknown>; detectChanges(): void }) {
    i18n.setPreference(language);
    fixture.detectChanges();
    await fixture.whenStable();
  }

  it('explains findings in English, then in Spanish after a switch', async () => {
    const domain = await renderFinding(LOOKALIKE);
    expect(domain.el.querySelector('strong')?.textContent).toBe('Look-alike domain');
    expect(domain.text()).toContain('uses a Cyrillic “а” (U+0430) in place of a Latin “a”. It is not example-bank.com.');
    await switchTo('es', domain.fixture);
    expect(domain.el.querySelector('strong')?.textContent).toBe('Dominio que imita a otro');
    expect(domain.text()).toContain('usa una «а» cirílica (U+0430) en lugar de una «a» latina. No es example-bank.com.');
    // The impostor letter stays wrapped in code, with a localized explanation.
    expect(domain.el.querySelector('code .homoglyph')?.getAttribute('title')).toBe('Letra cirílica, U+0430');

    const link = await renderFinding(LINK);
    expect(link.text()).toContain('Muestra a.example.org, pero en realidad abre b.example.net');
    expect(link.el.querySelector('code.real')?.textContent).toBe('b.example.net');
    await switchTo('en', link.fixture);
    expect(link.text()).toContain('Shows a.example.org — really opens b.example.net');
  });

  it('localizes counts, attachment types and sender mismatches in Spanish', async () => {
    i18n.setPreference('es');

    expect((await renderFinding(HIDDEN)).text()).toContain('1 palabra de texto blanco sobre blanco.');

    const file = await renderFinding(ATTACHMENT);
    expect(file.el.querySelector('strong')?.textContent).toBe('Adjunto de riesgo');
    expect(file.el.querySelector('code')?.textContent).toBe('invoice.pdf.exe');
    expect(file.text()).toContain('es un programa de Windows que se hace pasar por un archivo PDF. La descarga está desactivada.');

    // A type the catalog does not know is shown as Rust words it.
    expect((await renderFinding(UNKNOWN_TYPE)).text()).toContain('es un archivo de tipo «Something new». La descarga');

    expect((await renderFinding(UNICODE)).text()).toContain('2 controles de dirección del texto: pueden reordenar');

    const reply = await renderFinding(REPLY_TO);
    expect(reply.text()).toContain('Las respuestas van a collect@example.net, no a help@example.com');
    expect(reply.el.querySelector('code.real')?.textContent).toBe('collect@example.net');
  });

  it('explains a trusted sender whose authentication failed, in both languages', async () => {
    const { fixture, el, text } = await renderFinding(AUTH_FAILED);
    expect(el.classList.contains('risk')).toBe(true);
    expect(el.querySelector('strong')?.textContent).toBe('Trusted sender, failed authentication');
    expect(text()).toContain('claims to come from a sender you trust, but the receiving server’s SPF and DMARC check failed. It is likely spoofed.');

    await switchTo('es', fixture);
    expect(el.querySelector('strong')?.textContent).toBe('Remitente de confianza con autenticación fallida');
    expect(text()).toContain('la comprobación SPF y DMARC del servidor de recepción ha fallado. Es probable que sea una suplantación.');
  });

  it('shows informational findings calmly', async () => {
    const { el } = await renderFinding({ ...LINK, severity: 'info' });
    expect(el.classList.contains('info')).toBe(true);
    expect(el.classList.contains('risk')).toBe(false);
  });

  describe('trusted senders in the security panel', () => {
    async function renderHud(message: Message) {
      const fixture = TestBed.createComponent(SecurityHud);
      fixture.componentRef.setInput('message', message);
      await fixture.whenStable();
      return { fixture, el: fixture.nativeElement as HTMLElement };
    }

    const base = (): Message => TestBed.inject(MailStore).messages()[0]!;

    it('flags a trusted sender that failed authentication, offering to stop trusting it', async () => {
      const message: Message = {
        ...base(),
        trustedSender: true,
        security: { verdict: 'suspicious', headline: '', summary: '', findings: [AUTH_FAILED], hiddenLayers: [] },
      };
      const { fixture, el } = await renderHud(message);
      expect(el.querySelector('h2')?.textContent).toBe('This message looks like phishing');
      expect(el.querySelector('tab-finding[data-kind=trustedSenderAuthFailed]')).not.toBeNull();
      expect(el.textContent).toContain('Stop trusting this sender');
      expect(el.textContent).not.toContain('I trust this sender');

      await switchTo('es', fixture);
      expect(el.textContent).toContain('Remitente de confianza con autenticación fallida');
      expect(el.textContent).toContain('Dejar de confiar en este remitente');
    });

    it('shows informational findings without an alert, under the reveal', async () => {
      const message: Message = {
        ...base(),
        trustedSender: true,
        security: {
          verdict: 'informational',
          headline: '',
          summary: '',
          findings: [{ ...HIDDEN, severity: 'info' }],
          hiddenLayers: [{ technique: 'whiteOnWhite', wordCount: 1, segments: [{ kind: 'text', text: 'secret' }] }],
        },
      };
      const { fixture, el } = await renderHud(message);
      expect(el.querySelector('tab-hud-alert')).toBeNull();
      const reveal = el.querySelector('details.scan.info')!;
      expect(reveal.querySelector('summary')?.textContent).toContain('Show what was hidden');
      expect(reveal.querySelector('summary')?.textContent).toContain('1 NOTE');
      expect(reveal.querySelector('tab-finding.info')).not.toBeNull();
      expect(reveal.textContent).toContain('secret');

      await switchTo('es', fixture);
      expect(reveal.querySelector('summary')?.textContent).toContain('Mostrar lo que se ocultó');
      expect(reveal.querySelector('summary')?.textContent).toContain('1 NOTA');
    });
  });

  describe('security banner', () => {
    const assessment = (verdict: SecurityAssessment['verdict']): SecurityAssessment => ({
      verdict,
      headline: 'RUST HEADLINE',
      summary: 'RUST SUMMARY',
      findings: [LINK],
      hiddenLayers: [],
    });

    async function renderHud(verdict: SecurityAssessment['verdict']) {
      const store = TestBed.inject(MailStore);
      const message: Message = { ...store.messages()[0]!, security: assessment(verdict), trustedSender: false };
      const fixture = TestBed.createComponent(SecurityHud);
      fixture.componentRef.setInput('message', message);
      await fixture.whenStable();
      return { fixture, el: fixture.nativeElement as HTMLElement };
    }

    it('words the title and summary from the verdict, never from the headline Rust sent', async () => {
      const { fixture, el } = await renderHud('suspicious');
      expect(el.querySelector('h2')?.textContent).toBe('This message looks like phishing');
      expect(el.textContent).toContain('Nothing has been opened.');
      expect(el.textContent).toContain('THREAT SCAN · SUSPICIOUS · 1 SIGNAL');
      expect(el.textContent).not.toContain('RUST');

      await switchTo('es', fixture);
      expect(el.querySelector('h2')?.textContent).toBe('Este mensaje parece phishing');
      expect(el.textContent).toContain('No se ha abierto nada.');
      expect(el.textContent).toContain('ANÁLISIS DE AMENAZAS · SOSPECHOSO · 1 SEÑAL');
      expect(el.textContent).toContain('Denunciar phishing');
      expect(el.textContent).not.toContain('RUST');
    });

    it('uses the caution wording for a caution verdict', async () => {
      i18n.setPreference('es');
      const { el } = await renderHud('caution');
      expect(el.querySelector('h2')?.textContent).toBe('Este mensaje oculta o disfraza algo');
      expect(el.textContent).toContain('PRECAUCIÓN');
      expect(el.textContent).not.toContain('RUST');
    });
  });

  it('renders the message list in Spanish', async () => {
    i18n.setPreference('es');
    const fixture = TestBed.createComponent(MessageList);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect(el.getAttribute('aria-label')).toBe('Mensajes');
    expect(el.querySelector('h1')?.textContent).toBe('Bandeja unificada');
    expect(el.querySelector('.scope')?.textContent).toBe('Todas las cuentas');
    expect(el.querySelector('.ftab .lbl')?.textContent).toBe('Recibidos');
    expect(el.querySelector('.filter input')?.getAttribute('placeholder')).toBe('Filtrar esta carpeta');
    expect(el.querySelector('.dens-btn')?.getAttribute('aria-label')).toBe('Lista compacta');
    expect(el.querySelector('.lbar')?.textContent).toMatch(/\d+ mensajes/);
    expect(el.querySelector('.lbar')?.textContent).toContain('sin leer');

    i18n.setPreference('en');
    fixture.detectChanges();
    await fixture.whenStable();
    expect(el.querySelector('h1')?.textContent).toBe('Unified inbox');
    expect(el.querySelector('.lbar')?.textContent).toMatch(/\d+ messages/);
  });

  it('renders the reading sheet in Spanish', async () => {
    i18n.setPreference('es');
    const view = TestBed.inject(MailboxView);
    const fixture = TestBed.createComponent(ReadingSheet);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('tab-empty-state')?.textContent).toContain('Nada seleccionado');
    expect(el.querySelectorAll('tab-empty-state kbd')).toHaveLength(2);

    const message = view.visible().find((m) => m.attachments.some((a) => a.blockedReason))!;
    view.select(message.id);
    fixture.detectChanges();
    await fixture.whenStable();
    expect(el.getAttribute('aria-label')).toBe('Panel de lectura');
    expect(el.querySelector('[role=toolbar]')?.getAttribute('aria-label')).toBe('Acciones del mensaje');
    expect(el.querySelector('.tools .icon-btn')?.getAttribute('aria-label')).toBe('Responder');
    expect(el.querySelector('.p-to')?.textContent).toMatch(/^Para .* · vía /);
    // A blocked attachment shows a localized reason; Rust's own words stay in the tooltip.
    const blocked = el.querySelector('.att.risky .att-name span:last-child')!;
    expect(blocked.textContent).toBe('Bloqueado: puede ejecutar código en este equipo');
    expect(blocked.getAttribute('title')).toBe(message.attachments.find((a) => a.blockedReason)!.blockedReason);
  });
});
