// Typed model of the security findings the mail detector produces (see docs/ARCHITECTURE.md,
// "Security findings"). The UI renders these as text; it never receives or renders raw HTML.

import type { TextSegment } from '@tab/ui';

import type { I18n, MessageKey } from '../i18n';

/** `info`: shown for information only, never drives the verdict (a trusted sender's findings). */
export type Severity = 'info' | 'warning' | 'critical';

/** Sender authentication methods the receiving server reports. */
export type AuthMethod = 'spf' | 'dkim' | 'dmarc';

/** How the sender hid content from view. */
export type HidingTechnique =
  | 'zeroFontSize'
  | 'whiteOnWhite'
  | 'zeroWidthCharacters'
  | 'offscreen'
  | 'notDisplayed'
  | 'transparent'
  | 'clipped'
  | 'htmlComment';

/** Invisible or direction-changing Unicode found in the message. */
export type UnicodeCategory = 'bidi' | 'zeroWidth' | 'unicodeTags' | 'controls' | 'variationSelectors' | 'blankLookalike';

/** Parts of a message the detector could not check (shown, never hidden). */
export type UncheckedReason =
  | 'unparsedHtml'
  | 'uncheckedCss'
  | 'linksTruncated'
  | 'manyAttachments'
  | 'archiveNotScanned'
  | 'tooLarge'
  | 'inspectionFailed';

export interface CharacterSubstitution {
  /** The look-alike character found, for example the Cyrillic "а". */
  readonly found: string;
  /** The character it imitates, for example the Latin "a". */
  readonly imitates: string;
  readonly script: string;
}

export type Finding =
  | {
      readonly kind: 'lookalikeDomain';
      readonly severity: Severity;
      /** Domain as received (may contain look-alike characters). */
      readonly domain: string;
      /** The legitimate domain it imitates. */
      readonly imitates: string;
      readonly substitutions: readonly CharacterSubstitution[];
    }
  | {
      readonly kind: 'linkMismatch';
      readonly severity: Severity;
      /** What the link text shows. */
      readonly shownUrl: string;
      /** Where the link really goes. */
      readonly actualUrl: string;
    }
  | {
      readonly kind: 'hiddenText';
      readonly severity: Severity;
      readonly technique: HidingTechnique;
      readonly wordCount: number;
      /** Zero-width characters found in visible text. */
      readonly invisibleCharacters: number;
    }
  | {
      readonly kind: 'riskyAttachment';
      readonly severity: Severity;
      readonly fileName: string;
      /** Real extension, without the dot ("exe"). */
      readonly actualExtension: string;
      /** Human description of the real type ("Windows program"). */
      readonly actualType: string;
      /** What the name pretends to be ("PDF"). */
      readonly disguisedAs: string;
    }
  | {
      readonly kind: 'invisibleUnicode';
      readonly severity: Severity;
      readonly category: UnicodeCategory;
      readonly count: number;
    }
  | {
      readonly kind: 'alternativeMismatch';
      readonly severity: Severity;
      /** Words only in the plain-text part (at most 25). */
      readonly missingWords: readonly string[];
    }
  | {
      readonly kind: 'senderMismatch';
      readonly severity: Severity;
      readonly reason: 'displayNameSpoof' | 'replyToMismatch';
      readonly shown: string;
      readonly actual: string;
    }
  | {
      readonly kind: 'unchecked';
      readonly severity: Severity;
      readonly reason: UncheckedReason;
    }
  | {
      /** From a trusted sender, but the receiving server's authentication failed: likely spoofed. */
      readonly kind: 'trustedSenderAuthFailed';
      readonly severity: Severity;
      readonly failed: readonly AuthMethod[];
    };

export type FindingKind = Finding['kind'];

/** A piece of hidden content, decoded for display as inert text. */
export type HiddenSegment =
  | { readonly kind: 'text'; readonly text: string }
  | { readonly kind: 'invisible'; readonly name: string; readonly codePoint: string };

export interface HiddenLayer {
  readonly technique: HidingTechnique;
  readonly wordCount?: number;
  readonly segments: readonly HiddenSegment[];
}

/** `informational`: a trusted sender's message whose findings are all informational (no banner). */
export type Verdict = 'suspicious' | 'caution' | 'informational';

export interface SecurityAssessment {
  readonly verdict: Verdict;
  readonly headline: string;
  readonly summary: string;
  readonly findings: readonly Finding[];
  readonly hiddenLayers: readonly HiddenLayer[];
}

/** Title of each finding kind. */
export const FINDING_TITLES: Record<FindingKind, MessageKey> = {
  lookalikeDomain: 'mail.finding.title.lookalikeDomain',
  linkMismatch: 'mail.finding.title.linkMismatch',
  hiddenText: 'mail.finding.title.hiddenText',
  riskyAttachment: 'mail.finding.title.riskyAttachment',
  invisibleUnicode: 'mail.finding.title.invisibleUnicode',
  alternativeMismatch: 'mail.finding.title.alternativeMismatch',
  senderMismatch: 'mail.finding.title.senderMismatch',
  unchecked: 'mail.finding.title.unchecked',
  trustedSenderAuthFailed: 'mail.finding.title.trustedSenderAuthFailed',
};

/** Display names of the authentication methods (not translated: they are protocol names). */
export const AUTH_METHOD_NAMES: Record<AuthMethod, string> = { spf: 'SPF', dkim: 'DKIM', dmarc: 'DMARC' };

/** Short label of a hiding technique (HUD layer tags). */
export const TECHNIQUE_LABELS: Record<HidingTechnique, MessageKey> = {
  zeroFontSize: 'mail.technique.zeroFontSize',
  whiteOnWhite: 'mail.technique.whiteOnWhite',
  zeroWidthCharacters: 'mail.technique.zeroWidthCharacters',
  offscreen: 'mail.technique.offscreen',
  notDisplayed: 'mail.technique.notDisplayed',
  transparent: 'mail.technique.transparent',
  clipped: 'mail.technique.clipped',
  htmlComment: 'mail.technique.htmlComment',
};

/** "{words} set to a 0 px font": what a hiding technique did to the words. */
export const HIDDEN_TEXT: Record<HidingTechnique, MessageKey> = {
  zeroFontSize: 'mail.finding.hidden.zeroFontSize',
  whiteOnWhite: 'mail.finding.hidden.whiteOnWhite',
  zeroWidthCharacters: 'mail.finding.hidden.zeroWidthCharacters',
  offscreen: 'mail.finding.hidden.offscreen',
  notDisplayed: 'mail.finding.hidden.notDisplayed',
  transparent: 'mail.finding.hidden.transparent',
  clipped: 'mail.finding.hidden.clipped',
  htmlComment: 'mail.finding.hidden.htmlComment',
};

/** Plural entries ("{n} text-direction controls") for each invisible Unicode category. */
export const UNICODE_LABELS: Record<UnicodeCategory, MessageKey> = {
  bidi: 'mail.unicode.bidi',
  zeroWidth: 'mail.unicode.zeroWidth',
  unicodeTags: 'mail.unicode.unicodeTags',
  controls: 'mail.unicode.controls',
  variationSelectors: 'mail.unicode.variationSelectors',
  blankLookalike: 'mail.unicode.blankLookalike',
};

export const UNCHECKED_TEXT: Record<UncheckedReason, MessageKey> = {
  unparsedHtml: 'mail.finding.unchecked.unparsedHtml',
  uncheckedCss: 'mail.finding.unchecked.uncheckedCss',
  linksTruncated: 'mail.finding.unchecked.linksTruncated',
  manyAttachments: 'mail.finding.unchecked.manyAttachments',
  archiveNotScanned: 'mail.finding.unchecked.archiveNotScanned',
  tooLarge: 'mail.finding.unchecked.tooLarge',
  inspectionFailed: 'mail.finding.unchecked.inspectionFailed',
};

/** Script names the detector reports (`CharacterSubstitution.script`), localized. */
export const SCRIPT_NAMES: Readonly<Record<string, MessageKey>> = {
  Cyrillic: 'mail.script.cyrillic',
  Greek: 'mail.script.greek',
};

/**
 * Real types the detector reports for risky attachments (`actualType`, English from Rust),
 * mapped to localized descriptions with their article. Unknown types use `mail.fileType.other`.
 */
export const FILE_TYPES: Readonly<Record<string, MessageKey>> = {
  'Windows program': 'mail.fileType.windowsProgram',
  'Windows screen saver (a program)': 'mail.fileType.screenSaver',
  'Windows installer': 'mail.fileType.installer',
  'Control panel extension (a program)': 'mail.fileType.controlPanel',
  Script: 'mail.fileType.script',
  'PowerShell script': 'mail.fileType.powerShell',
  'HTML application (a program)': 'mail.fileType.htmlApplication',
  'Registry file': 'mail.fileType.registry',
  Shortcut: 'mail.fileType.shortcut',
  'Disk image': 'mail.fileType.diskImage',
  'Java program': 'mail.fileType.java',
  'Web page': 'mail.fileType.webPage',
  'Image that can run scripts': 'mail.fileType.scriptableImage',
  'Word document with macros': 'mail.fileType.wordMacros',
  'Excel workbook with macros': 'mail.fileType.excelMacros',
  'PowerPoint presentation with macros': 'mail.fileType.powerPointMacros',
  'Excel add-in with macros': 'mail.fileType.excelAddIn',
  'OneNote notebook': 'mail.fileType.oneNote',
  'Compiled help file': 'mail.fileType.compiledHelp',
  'File with a disguised name': 'mail.fileType.disguisedName',
  'Windows program library': 'mail.fileType.programLibrary',
  'Windows app installer': 'mail.fileType.appInstaller',
  'Windows installer patch': 'mail.fileType.installerPatch',
  'ClickOnce application (a program)': 'mail.fileType.clickOnce',
  'Windows gadget (a program)': 'mail.fileType.gadget',
  'Internet shortcut': 'mail.fileType.internetShortcut',
  'Windows Explorer command file': 'mail.fileType.explorerCommand',
  'Windows location file': 'mail.fileType.locationFile',
  'Setup information file (can run programs)': 'mail.fileType.setupInformation',
  'Script component': 'mail.fileType.scriptComponent',
  'Excel add-in (a program)': 'mail.fileType.excelProgramAddIn',
  'Word template with macros': 'mail.fileType.wordTemplateMacros',
  'Excel template with macros': 'mail.fileType.excelTemplateMacros',
  'PowerPoint template with macros': 'mail.fileType.powerPointTemplateMacros',
  'PowerPoint slide show with macros': 'mail.fileType.powerPointShowMacros',
  'PowerPoint slide with macros': 'mail.fileType.powerPointSlideMacros',
  'PowerPoint add-in with macros': 'mail.fileType.powerPointAddIn',
  'Access database (can run code)': 'mail.fileType.accessDatabase',
  'Web archive': 'mail.fileType.webArchive',
  'Excel web query': 'mail.fileType.excelWebQuery',
  'Spreadsheet file that can run commands': 'mail.fileType.commandSpreadsheet',
};

/** Scripts commonly used to imitate Latin letters. */
export type ConfusableScript = 'Cyrillic' | 'Greek';

const SCRIPTS: readonly { name: ConfusableScript; from: number; to: number }[] = [
  { name: 'Cyrillic', from: 0x0400, to: 0x04ff },
  { name: 'Greek', from: 0x0370, to: 0x03ff },
];

export function codePointLabel(char: string): string {
  return 'U+' + (char.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, '0');
}

/** Explanation of a marked character ("Cyrillic letter, U+0430"). */
export type ConfusableLabel = (script: ConfusableScript, codePoint: string) => string;

const ENGLISH_LABEL: ConfusableLabel = (script, codePoint) => `${script} letter, ${codePoint}`;

/** The explanation in the active language ("Letra cirílica, U+0430"); read inside a `computed`. */
export function confusableLabel(i18n: I18n): ConfusableLabel {
  return (script, codePoint) =>
    i18n.t('mail.confusable.mark', { script: i18n.t(SCRIPT_NAMES[script]!), code: codePoint });
}

/**
 * Splits text so characters from scripts commonly used to imitate Latin letters are marked
 * (rendered highlighted, with an explanation). Pure text in, text segments out. `label` words
 * the explanation (localized by the caller); English by default.
 */
export function markConfusables(text: string, label: ConfusableLabel = ENGLISH_LABEL): TextSegment[] {
  const segments: TextSegment[] = [];
  let plain = '';
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    const script = SCRIPTS.find((s) => code >= s.from && code <= s.to);
    if (script) {
      if (plain) segments.push({ text: plain });
      plain = '';
      segments.push({ text: char, mark: label(script.name, codePointLabel(char)) });
    } else {
      plain += char;
    }
  }
  if (plain) segments.push({ text: plain });
  return segments;
}

/** Number of flagged signals, for badges ("SUSPICIOUS · 4"). */
export function signalCount(assessment: SecurityAssessment): number {
  return assessment.findings.length;
}
