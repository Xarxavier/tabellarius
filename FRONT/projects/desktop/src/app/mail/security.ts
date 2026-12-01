// Typed model of the security findings the mail detector produces (see docs/ARCHITECTURE.md,
// "Security findings"). The UI renders these as text; it never receives or renders raw HTML.

import type { TextSegment } from '@tab/ui';

export type Severity = 'warning' | 'critical';

/** How the sender hid content from view. */
export type HidingTechnique = 'zeroFontSize' | 'whiteOnWhite' | 'zeroWidthCharacters' | 'offscreen';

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

export type Verdict = 'suspicious' | 'caution';

export interface SecurityAssessment {
  readonly verdict: Verdict;
  readonly headline: string;
  readonly summary: string;
  readonly findings: readonly Finding[];
  readonly hiddenLayers: readonly HiddenLayer[];
}

export const FINDING_TITLES: Record<FindingKind, string> = {
  lookalikeDomain: 'Look-alike domain',
  linkMismatch: 'Link goes somewhere else',
  hiddenText: 'Hidden text',
  riskyAttachment: 'Risky attachment',
};

export const TECHNIQUE_LABELS: Record<HidingTechnique, string> = {
  zeroFontSize: 'font-size 0',
  whiteOnWhite: 'white on white',
  zeroWidthCharacters: 'zero-width characters',
  offscreen: 'positioned off-screen',
};

const SCRIPTS: readonly { name: string; from: number; to: number }[] = [
  { name: 'Cyrillic', from: 0x0400, to: 0x04ff },
  { name: 'Greek', from: 0x0370, to: 0x03ff },
];

export function codePointLabel(char: string): string {
  return 'U+' + (char.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, '0');
}

/**
 * Splits text so characters from scripts commonly used to imitate Latin letters are marked
 * (rendered highlighted, with an explanation). Pure text in, text segments out.
 */
export function markConfusables(text: string): TextSegment[] {
  const segments: TextSegment[] = [];
  let plain = '';
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    const script = SCRIPTS.find((s) => code >= s.from && code <= s.to);
    if (script) {
      if (plain) segments.push({ text: plain });
      plain = '';
      segments.push({ text: char, mark: `${script.name} letter, ${codePointLabel(char)}` });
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
