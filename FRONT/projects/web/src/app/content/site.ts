// Product copy and site configuration. Keep marketing text here, not in templates.

export const DEFAULT_REPOSITORY_URL = 'https://github.com/OWNER/REPO';

/** Reads the build-time repository URL, falling back to the placeholder. */
export function repositoryUrl(): string {
  const fromBuild = typeof TAB_REPOSITORY_URL === 'string' ? TAB_REPOSITORY_URL : '';
  return fromBuild || DEFAULT_REPOSITORY_URL;
}

export const site = {
  name: 'Tabellarius',
  tagline: 'Your mail, delivered safely.',
  description:
    'Tabellarius is a free, open-source desktop mail client for Windows that reads your mailboxes safely and hands your assistant only sanitized mail.',
  license: 'MIT',
  /** Override at build time with PUBLIC_REPOSITORY_URL. */
  repositoryUrl: repositoryUrl(),
} as const;

export const features = [
  {
    title: 'Read-only by design',
    body: 'Tabellarius reads your IMAP and Microsoft mailboxes without changing them. Nothing is sent, moved or deleted behind your back.',
  },
  {
    title: 'Phishing and hidden content detection',
    body: 'Suspicious senders, look-alike links, invisible text and tracking pixels are flagged before you, or your assistant, act on a message.',
  },
  {
    title: 'Encrypted on your PC',
    body: 'Account passwords and tokens stay in the Windows Credential Manager. Mail and account settings cached on your PC are encrypted with a key tied to your Windows account.',
  },
  {
    title: 'Ready for your assistant',
    body: 'Share sanitized mail with Maiordomus, the open-source assistant, so it can summarize and answer without seeing raw, risky content.',
  },
] as const;

export const securityPoints = [
  {
    title: 'No passwords here',
    body: 'Your account is the platform sign-on. Tabellarius never stores a password of its own.',
  },
  {
    title: 'Your mail stays on your machine',
    body: 'The desktop app talks to your mail provider directly. The website only knows who you are.',
  },
  {
    title: 'Untrusted by default',
    body: 'Every message is treated as hostile input: rendered without scripts or remote content until you decide.',
  },
  {
    title: 'Honest usage statistics',
    body: 'The desktop app reports anonymous usage: a random install id, when it opens and closes, its version and OS. Nothing about you or your mail. One switch in Settings turns it off.',
  },
] as const;
