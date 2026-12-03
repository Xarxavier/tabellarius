// Demo mailbox used by the in-memory store until the real sync engine exists.
// Example domains only (RFC 2606). Same content as the approved prototype.

import { Account, BodyInline, BodyParagraph, Folder, FOLDERS, Message } from '../mail/models';
import { SecurityAssessment } from '../mail/security';

export const MOCK_ACCOUNTS: readonly Account[] = [
  { id: 'work', label: 'Work', email: 'you@example.com', kind: 'Microsoft 365', color: '#7aa2ff' },
  { id: 'personal', label: 'Personal', email: 'you@example.org', kind: 'Gmail', color: '#c39bff' },
  { id: 'other', label: 'Club', email: 'you@example.net', kind: 'IMAP', color: '#6fe0a8' },
];

/**
 * Every account's role folders plus a few custom ones: Work has Projects › Alpha and a
 * non-selectable Clients group with Acme; Personal has an unsubscribed folder.
 */
export function mockFolders(accounts: readonly Account[] = MOCK_ACCOUNTS): Folder[] {
  const folders: Folder[] = [];
  const base = { parentKey: null, selectable: true, subscribed: true, unread: null, total: null, synced: true };
  for (const account of accounts) {
    for (const f of FOLDERS) {
      folders.push({ ...base, key: f.id, accountId: account.id, role: f.id, name: f.label });
    }
  }
  const custom = (key: `f${number}`, accountId: string, name: string, extra: Partial<Folder> = {}): Folder => ({
    ...base,
    key,
    accountId,
    role: null,
    name,
    synced: false,
    ...extra,
  });
  if (accounts.some((a) => a.id === 'work')) {
    folders.push(
      custom('f1', 'work', 'Projects', { unread: 1, total: 4 }),
      custom('f2', 'work', 'Alpha', { parentKey: 'f1', unread: 2, total: 9 }),
      custom('f3', 'work', 'Clients', { selectable: false }),
      custom('f4', 'work', 'Acme', { parentKey: 'f3' }),
    );
  }
  if (accounts.some((a) => a.id === 'personal')) {
    folders.push(custom('f5', 'personal', 'Old newsletters', { subscribed: false }));
  }
  return folders;
}

const text = (t: string): BodyInline => ({ kind: 'text', text: t });
const blocked = (t: string): BodyInline => ({ kind: 'blockedLink', text: t });
const para = (...inlines: (string | BodyInline)[]): BodyParagraph => ({
  inlines: inlines.map((i) => (typeof i === 'string' ? text(i) : i)),
});
const paras = (...lines: string[]): BodyParagraph[] => lines.map((l) => para(l));

/** Cyrillic "а" (U+0430) in place of the Latin "a". */
const LOOKALIKE_DOMAIN = 'exаmple-bank.com';

const BANK_PHISHING: SecurityAssessment = {
  verdict: 'suspicious',
  headline: 'This message looks like phishing',
  summary: 'Nothing has been opened. Links and the attachment stay blocked until you decide.',
  findings: [
    {
      kind: 'lookalikeDomain',
      severity: 'warning',
      domain: LOOKALIKE_DOMAIN,
      imitates: 'example-bank.com',
      substitutions: [{ found: 'а', imitates: 'a', script: 'Cyrillic' }],
    },
    {
      kind: 'linkMismatch',
      severity: 'warning',
      shownUrl: 'example-bank.com/account',
      actualUrl: 'example-bank.com.verify-login.example',
    },
    {
      kind: 'hiddenText',
      severity: 'warning',
      technique: 'zeroFontSize',
      wordCount: 212,
      invisibleCharacters: 3,
    },
    {
      kind: 'riskyAttachment',
      severity: 'critical',
      fileName: 'invoice.pdf.exe',
      actualExtension: 'exe',
      actualType: 'Windows program',
      disguisedAs: 'PDF',
    },
  ],
  hiddenLayers: [
    {
      technique: 'zeroFontSize',
      wordCount: 212,
      segments: [
        {
          kind: 'text',
          text: 'Thank you for being a valued customer. Our team reviews accounts regularly to keep them safe and up to date with current regulations…',
        },
      ],
    },
    {
      technique: 'zeroWidthCharacters',
      segments: [
        { kind: 'text', text: 'Confirm your' },
        { kind: 'invisible', name: 'ZWSP', codePoint: 'U+200B' },
        { kind: 'text', text: 'account at' },
        { kind: 'invisible', name: 'ZWSP', codePoint: 'U+200B' },
        { kind: 'text', text: 'once to' },
        { kind: 'invisible', name: 'ZWNJ', codePoint: 'U+200C' },
        { kind: 'text', text: 'restore access.' },
      ],
    },
  ],
};

const PARCEL_CAUTION: SecurityAssessment = {
  verdict: 'caution',
  headline: 'Check this link before you click',
  summary: 'One finding. The link is blocked until you decide.',
  findings: [
    {
      kind: 'linkMismatch',
      severity: 'warning',
      shownUrl: 'example-post.org/track',
      actualUrl: 'track-parcel.example.net/r?id=8812',
    },
  ],
  hiddenLayers: [],
};

const REWARDS_SCAM: SecurityAssessment = {
  verdict: 'suspicious',
  headline: 'This message looks like a scam',
  summary: 'Moved to Spam automatically.',
  findings: [
    {
      kind: 'linkMismatch',
      severity: 'warning',
      shownUrl: 'rewards.example.org',
      actualUrl: 'claim-now.example.net',
    },
    {
      kind: 'hiddenText',
      severity: 'warning',
      technique: 'whiteOnWhite',
      wordCount: 86,
      invisibleCharacters: 0,
    },
  ],
  hiddenLayers: [
    {
      technique: 'whiteOnWhite',
      wordCount: 86,
      segments: [
        {
          kind: 'text',
          text: 'Lorem promotional filler designed to look like a normal newsletter…',
        },
      ],
    },
  ],
};

const INVITE_PHISHING: SecurityAssessment = {
  verdict: 'suspicious',
  headline: 'This invitation looks like phishing',
  summary: 'It was not added to your calendar. Links stay blocked until you decide.',
  findings: [
    {
      kind: 'lookalikeDomain',
      severity: 'warning',
      domain: LOOKALIKE_DOMAIN,
      imitates: 'example-bank.com',
      substitutions: [{ found: 'а', imitates: 'a', script: 'Cyrillic' }],
    },
  ],
  hiddenLayers: [],
};

/** A day at a given UTC hour, relative to now (demo data only). */
function dayAt(now: Date, daysAhead: number, hourUtc: number, minute = 0): Date {
  const d = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate() + daysAhead, hourUtc, minute));
  return d;
}

function utcStamp(d: Date): string {
  return d.toISOString().replace(/[-:]/g, '').replace(/\.\d{3}/, '');
}

/** Builds a METHOD:REQUEST text/calendar part like the ones mail clients send. */
function inviteIcs(i: {
  uid: string;
  start: string;
  end: string;
  title: string;
  location: string;
  organizer: string;
  organizerName: string;
  rrule?: string;
}): string {
  return [
    'BEGIN:VCALENDAR',
    'VERSION:2.0',
    'PRODID:-//Example//Calendar//EN',
    'METHOD:REQUEST',
    'BEGIN:VEVENT',
    `UID:${i.uid}`,
    'SEQUENCE:0',
    `DTSTART:${i.start}`,
    `DTEND:${i.end}`,
    `SUMMARY:${i.title}`,
    `LOCATION:${i.location}`,
    `ORGANIZER;CN=${i.organizerName}:mailto:${i.organizer}`,
    `ATTENDEE;CN=You;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:you@example.com`,
    ...(i.rrule ? [`RRULE:${i.rrule}`] : []),
    'END:VEVENT',
    'END:VCALENDAR',
  ].join('\r\n');
}

type Seed = Partial<Message> & Pick<Message, 'accountId' | 'from' | 'subject' | 'date'>;

let sequence = 0;

export function createMessage(seed: Seed): Message {
  const account = MOCK_ACCOUNTS.find((a) => a.id === seed.accountId);
  return {
    id: `m${++sequence}`,
    folder: 'inbox',
    to: account?.email ?? '',
    cc: '',
    body: [],
    unread: false,
    flagged: false,
    verified: false,
    needsReply: false,
    attachments: [],
    images: [],
    security: null,
    trustedSender: false,
    ...seed,
  };
}

export interface MockMailbox {
  readonly delivered: Message[];
  /** Delivered by the first sync. */
  readonly pending: Message[];
  /** Delivered one per later sync. */
  readonly pool: Seed[];
}

export function mockMailbox(now: Date, bulkArchiveSize = 0): MockMailbox {
  const ago = (minutes: number) => new Date(now.getTime() - minutes * 60_000);
  const day = (daysBack: number, h: number, m: number) => {
    const d = new Date(now);
    d.setHours(0, 0, 0, 0);
    d.setDate(d.getDate() - daysBack);
    d.setHours(h, m, 0, 0);
    return d;
  };

  const delivered: Message[] = [
    createMessage({
      accountId: 'personal',
      date: ago(38),
      unread: true,
      from: { name: 'Example Bank Security', email: `security@${LOOKALIKE_DOMAIN}` },
      subject: 'Action required: your account is limited',
      security: BANK_PHISHING,
      body: [
        para('Dear customer,'),
        para(
          'We detected unusual sign-in activity on your account. To keep your account safe, access has been limited until you confirm your details.',
        ),
        para(blocked('Confirm my account')),
        para('Please review the attached invoice for the pending charge.'),
      ],
      attachments: [
        { name: 'invoice.pdf.exe', size: '412 KB', blockedReason: 'Blocked · Windows program disguised as a PDF' },
      ],
    }),
    createMessage({
      accountId: 'work',
      date: ago(65),
      unread: true,
      verified: true,
      needsReply: true,
      from: { name: 'Finance Team', email: 'finance@example.com' },
      subject: 'Q1 budget review — final numbers',
      body: [
        ...paras(
          'Hi,',
          'Attached is the revised budget sheet. The changes are on the third tab: travel moved to Q2 and the tooling line now includes the new licences.',
          'Could you confirm by Friday so we can close the quarter?',
        ),
        para('Thanks,', { kind: 'lineBreak' }, 'Finance Team'),
      ],
      attachments: [{ name: 'budget-q1.xlsx', size: '48 KB' }],
    }),
    createMessage({
      accountId: 'work',
      date: ago(110),
      unread: true,
      needsReply: true,
      from: { name: 'Design Lead', email: 'design.lead@example.com' },
      subject: 'Review on Thursday?',
      body: paras(
        'Hey,',
        'Could we move the design review to Thursday morning? I would like to show the new onboarding flow before we hand it over.',
        'Let me know what works for you.',
      ),
    }),
    createMessage({
      accountId: 'work',
      date: ago(150),
      unread: true,
      verified: true,
      from: { name: 'Design Lead', email: 'design.lead@example.com' },
      subject: 'Invitation: Design review — onboarding flow',
      invite: inviteIcs({
        uid: 'design-review-onboarding@example.com',
        start: utcStamp(dayAt(now, 2, 9)),
        end: utcStamp(dayAt(now, 2, 10)),
        title: 'Design review — onboarding flow',
        location: 'Room 2 / video',
        organizer: 'design.lead@example.com',
        organizerName: 'Design Lead',
        rrule: 'FREQ=WEEKLY;COUNT=3',
      }),
      body: paras(
        'You are invited to the design review of the new onboarding flow.',
        'We will go through slides 4–7 and decide on the empty states.',
      ),
    }),
    createMessage({
      accountId: 'personal',
      date: ago(300),
      unread: true,
      from: { name: 'Account Team', email: `calendar@${LOOKALIKE_DOMAIN}` },
      subject: 'Invitation: Account verification call',
      security: INVITE_PHISHING,
      invite: inviteIcs({
        uid: 'verify-call-7731@calendar.example.net',
        start: utcStamp(dayAt(now, 1, 15)),
        end: utcStamp(dayAt(now, 1, 15, 30)),
        title: 'Account verification call',
        location: 'Phone: we will call you',
        organizer: `calendar@${LOOKALIKE_DOMAIN}`,
        organizerName: 'Account Team',
      }),
      body: paras(
        'To restore full access, please accept this verification call.',
        'Have your card and online banking details ready.',
      ),
    }),
    createMessage({
      accountId: 'work',
      date: ago(190),
      verified: true,
      from: { name: 'Build Server', email: 'builds@ci.example.com' },
      subject: 'Nightly build passed',
      body: paras(
        'All pipelines completed successfully.',
        'Duration: 14 min · Tests: all passing · Artifacts are available for download from the build page.',
      ),
    }),
    createMessage({
      accountId: 'personal',
      date: ago(240),
      unread: true,
      from: { name: 'Weekend Market', email: 'news@market.example.org' },
      subject: 'This week: new stalls and later opening hours',
      images: [{ source: 'images.market.example.org/stalls.jpg' }],
      body: paras(
        'Hello neighbours,',
        'From this Saturday the market opens an hour later and stays until 3 pm. Three new stalls join us: fresh pasta, a bike repair corner and a used-books table.',
        'See you there!',
      ),
    }),
    createMessage({
      accountId: 'other',
      date: day(1, 18, 20),
      flagged: true,
      from: { name: 'Rowing Club Committee', email: 'committee@club.example.net' },
      subject: 'Regatta schedule',
      body: paras(
        'Hi all,',
        'Boats leave the dock at 7:00 sharp. Please confirm your seat by Wednesday so we can finalise the crews.',
        'The full schedule is attached.',
      ),
      attachments: [{ name: 'regatta-schedule.pdf', size: '220 KB' }],
    }),
    createMessage({
      accountId: 'personal',
      date: day(1, 16, 2),
      unread: true,
      from: { name: 'Parcel Notice', email: 'notice@parcel-delivery.example.net' },
      subject: 'Your parcel is waiting for delivery',
      images: [{ source: 'cdn.parcel-delivery.example.net/banner.png', variant: 2 }],
      security: PARCEL_CAUTION,
      body: [
        para('Your parcel could not be delivered because nobody was home.'),
        para(blocked('Schedule a new delivery')),
      ],
    }),
    createMessage({
      accountId: 'work',
      date: day(1, 11, 40),
      from: { name: 'Legal Office', email: 'legal@example.com' },
      subject: 'Contract draft v4',
      body: paras(
        'Hello,',
        'Here is version 4 of the contract with tracked changes in sections 3 and 7.',
        'Comments welcome before Monday.',
      ),
      attachments: [{ name: 'contract-v4.docx', size: '96 KB' }],
    }),
    createMessage({
      accountId: 'work',
      date: day(1, 9, 12),
      from: { name: 'IT Helpdesk', email: 'helpdesk@example.com' },
      subject: 'Laptop refresh: pick a time slot',
      body: paras(
        'Your laptop is due for replacement.',
        'Please pick a 30-minute slot next week for the hand-over. Bring your charger and any adapters.',
      ),
    }),
    createMessage({
      accountId: 'personal',
      date: day(3, 10, 5),
      verified: true,
      from: { name: 'Policy Desk', email: 'documents@insurance.example.org' },
      subject: 'Your policy documents',
      body: paras(
        'Your renewed home policy documents are attached.',
        'No action is needed unless something has changed.',
      ),
      attachments: [{ name: 'policy-2026.pdf', size: '1.2 MB' }],
    }),
    createMessage({
      accountId: 'other',
      date: day(4, 20, 15),
      from: { name: 'Club Treasurer', email: 'treasurer@club.example.net' },
      subject: 'Membership fees for next season',
      body: paras(
        'Hi everyone,',
        'Fees for next season stay the same. Payment details are in the members area as usual.',
      ),
    }),
    createMessage({
      accountId: 'work',
      date: day(5, 15, 30),
      flagged: true,
      from: { name: 'Team Lead', email: 'team.lead@example.com' },
      subject: 'Offsite agenda draft',
      body: paras(
        'Draft agenda for the offsite is below. Day one is planning, day two is hands-on.',
        'Add anything you think is missing.',
      ),
    }),
    createMessage({
      accountId: 'personal',
      date: day(6, 12, 0),
      from: { name: 'Photo Archive', email: 'albums@photos.example.org' },
      subject: 'Your album is ready to share',
      images: [{ source: 'thumbs.photos.example.org/album-cover.jpg', variant: 2 }],
      body: paras(
        'Your album “Autumn walk” finished uploading.',
        'You can share it with a link from the album page.',
      ),
    }),
    createMessage({
      accountId: 'work',
      folder: 'sent',
      date: day(1, 10, 2),
      from: { name: 'You', email: 'you@example.com' },
      to: 'finance@example.com',
      subject: 'Re: Q1 forecast',
      body: paras(
        'Thanks — numbers look right to me. I will send the final sign-off once the budget review is done.',
      ),
    }),
    createMessage({
      accountId: 'work',
      folder: 'drafts',
      date: day(2, 17, 45),
      from: { name: 'You', email: 'you@example.com' },
      to: 'design.lead@example.com',
      subject: 'Notes for Thursday review',
      draftText: 'Points to cover:\n- onboarding copy\n- empty states',
      body: [para('Points to cover:', { kind: 'lineBreak' }, '- onboarding copy', { kind: 'lineBreak' }, '- empty states')],
    }),
    createMessage({
      accountId: 'personal',
      folder: 'spam',
      date: day(2, 3, 12),
      unread: true,
      from: { name: 'Rewards Center', email: 'prize@rewards-center.example.net' },
      subject: 'Congratulations, you have been selected',
      security: REWARDS_SCAM,
      body: [para('You have been selected for an exclusive voucher.'), para(blocked('Claim my voucher'))],
    }),
    createMessage({
      accountId: 'work',
      folder: 'archive',
      date: day(20, 9, 0),
      from: { name: 'People Team', email: 'people@example.com' },
      subject: 'Welcome to the team',
      body: paras('Welcome aboard! Your first-week schedule is in the shared calendar.'),
    }),
    ...bulkArchive(bulkArchiveSize, now),
  ];

  const pending: Message[] = [
    createMessage({
      accountId: 'work',
      date: ago(4),
      unread: true,
      needsReply: true,
      from: { name: 'Design Lead', email: 'design.lead@example.com' },
      subject: 'Slides for Thursday',
      body: paras(
        'Attached the slides for Thursday. Have a look at pages 4–7, that is where I need your call.',
      ),
      attachments: [{ name: 'review-slides.pdf', size: '3.4 MB' }],
    }),
    createMessage({
      accountId: 'other',
      date: ago(12),
      unread: true,
      from: { name: 'Rowing Club Committee', email: 'committee@club.example.net' },
      subject: 'Crew list is up',
      body: paras('The crews for Saturday are posted. Check your boat and seat number.'),
    }),
  ];

  const pool: Seed[] = [
    {
      accountId: 'work',
      date: now,
      verified: true,
      from: { name: 'Build Server', email: 'builds@ci.example.com' },
      subject: 'Release candidate ready',
      body: paras('The release candidate passed all checks and is ready for review.'),
    },
    {
      accountId: 'personal',
      date: now,
      from: { name: 'Library Desk', email: 'loans@library.example.org' },
      subject: 'Your reserved book is available',
      body: paras('The book you reserved is ready for pick-up at the front desk for the next 7 days.'),
    },
  ];

  return { delivered, pending, pool };
}

const BULK_SENDERS = [
  { name: 'Build Server', email: 'builds@ci.example.com', account: 'work' },
  { name: 'Finance Team', email: 'finance@example.com', account: 'work' },
  { name: 'Weekend Market', email: 'news@market.example.org', account: 'personal' },
  { name: 'Club Treasurer', email: 'treasurer@club.example.net', account: 'other' },
] as const;

/** Old archived mail, to exercise the virtualized list with thousands of rows. */
function bulkArchive(count: number, now: Date): Message[] {
  return Array.from({ length: count }, (_, i) => {
    const sender = BULK_SENDERS[i % BULK_SENDERS.length]!;
    return createMessage({
      accountId: sender.account,
      folder: 'archive',
      date: new Date(now.getTime() - (30 + i) * 3_600_000 * 6),
      from: { name: sender.name, email: sender.email },
      subject: `Archived update #${count - i}`,
      body: paras(`Archived message ${count - i} from ${sender.name}.`),
    });
  });
}
