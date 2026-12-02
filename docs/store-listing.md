# Microsoft Store listing (draft)

Draft text for the Partner Center listing (language: English). It must stay honest: list only what the app does today and mark everything else as coming soon. Re-check it against the app before every submission, and keep it consistent with the privacy policy (`/privacy`).

> Status when this draft was written: the desktop app is an early preview. It does **not** connect to real mailboxes yet; the mail and calendar it shows are built-in sample data that demonstrate the security features. Submit to the Store only when that is acceptable for the listing below (it says so), or update the listing once real accounts work.

## Product name

Tabellarius

## Short description (≤ 100 characters)

> Security-first, read-only mail client for Windows. Free and open source. Early preview.

(86 characters)

## Description (≤ 10,000 characters)

> Tabellarius is a free, open-source desktop mail client for Windows built around one goal: reading your mail safely.
>
> Most phishing works because a message looks trustworthy at a glance. Tabellarius treats every message as untrusted input. It shows mail as plain text, never runs scripts or loads remote content, and explains in plain words why a message looks dangerous before you act on it.
>
> EARLY PREVIEW
> This is an early preview. It does not connect to your mailboxes yet: the inbox and calendar you see are built-in sample messages and events that show how the security checks and the interface work. Connecting real accounts is coming soon.
>
> WHAT YOU CAN TRY TODAY
> • A security scan on every message: look-alike sender domains (for example a Cyrillic "а" in place of a Latin "a"), links whose text and real destination differ, hidden text (zero-size fonts, invisible characters) and risky attachments such as programs disguised as documents.
> • "Show what was hidden": see the layers a sender tried to hide from you.
> • Three security levels (Relaxed, Balanced, Strict) that decide how images, links and suspicious mail are handled.
> • A unified inbox with folders, stacked message cards and a reading sheet with the security findings.
> • A calendar with day, week, month and agenda views, time zones, recurring events and safe handling of meeting invitations (they are never added automatically).
> • A command palette (Ctrl+K) and keyboard navigation.
> • A dark "glass" interface with adjustable accent colour, glow and density.
>
> COMING SOON
> • Read-only connection to IMAP and Microsoft (Outlook.com, Microsoft 365) mailboxes and calendars. Read-only by design: Tabellarius will not send, move or delete mail behind your back.
> • Encryption on your PC: account passwords and tokens in the Windows Credential Manager; mail and account settings cached on your PC encrypted (AES-256) with a key tied to your Windows account.
> • Sharing sanitized mail with Maiordomus, the open-source personal assistant, so it can summarize and answer without seeing raw, risky content.
>
> PRIVACY
> Your mail and calendar stay on your PC. There are no ads and no data is ever sold. The app sends anonymous usage statistics (a random install id, a random id per run, when the app opens and closes, the app version and the operating system family) so we know how many people use it; one switch in Settings › Privacy & statistics turns it off immediately. The full privacy policy is linked from the app and the website.
>
> FREE AND OPEN SOURCE
> Tabellarius is MIT-licensed. The complete source code is public, so you can check exactly what it does.

## Feature bullets (≤ 20, each ≤ 200 characters)

1. Security scan on every message: look-alike domains, mismatched links, hidden text and disguised attachments.
2. "Show what was hidden" reveals text and characters a sender tried to hide.
3. Mail shown as plain text: no scripts, no remote images, no tracking pixels loaded.
4. Three security levels: Relaxed, Balanced and Strict.
5. Unified inbox with folders, message cards and a reading sheet with security findings.
6. Calendar with day, week, month and agenda views, time zones and recurring events.
7. Meeting invitations are parsed safely and never added automatically.
8. Command palette (Ctrl+K) and full keyboard navigation.
9. Adjustable dark glass interface: accent colour, glow and density.
10. Anonymous usage statistics with one switch to turn them off; no ads, no data sold.
11. Free and open source (MIT).
12. Early preview with built-in sample mail. Coming soon: read-only IMAP and Microsoft accounts.
13. Coming soon: mail cached on your PC encrypted and tied to your Windows account; secrets in the Windows Credential Manager.
14. Coming soon: sanitized mail for the Maiordomus open-source assistant.

## Search terms (≤ 7)

1. email client
2. phishing
3. secure mail
4. IMAP
5. open source
6. privacy
7. calendar

## Category

- Primary: **Productivity**
- Secondary (optional): Security

## What's new in this version

> First preview on the Microsoft Store. Explore the security scan, the reading sheet and the calendar with built-in sample mail. Connecting real IMAP and Microsoft accounts is coming soon.

## Additional listing fields

- Privacy policy URL: `https://<website>/privacy` (the deployment's own domain; never commit it here).
- Website: `https://<website>/`
- Support contact: the operator's privacy/support contact (same as `SITE_OPERATOR_EMAIL`).
- Copyright and trademark: `© Tabellarius contributors. MIT License.`
- System requirements: Windows 10 version 1809 (build 17763) or later, x64; Microsoft Edge WebView2 Runtime (included in Windows 11 and current Windows 10).
- Age rating questionnaire: no user-generated content shared with others, no purchases, no ads.
- Restricted capability `runFullTrust` justification: "Tabellarius is a desktop (Win32) application packaged with MSIX; runFullTrust is required for every full-trust desktop app."

## Screenshots to capture

Capture at **1920×1080** (or 1366×768) from the packaged app, in this order. Use only the built-in sample data (no real names or addresses), and caption each one.

1. **Unified inbox with a flagged phishing message** — the reading sheet showing the security scan ("This message looks like phishing" with its four signals). Caption: "See why a message is dangerous before you act."
2. **Show what was hidden** — the hidden-layers panel expanded on the same message. Caption: "Reveal text a sender tried to hide."
3. **Look-alike domain detail** — the finding with the Cyrillic/Latin character highlighted. Caption: "Spot look-alike senders."
4. **A safe, verified message** — the reading sheet of a normal message from a verified sender. Caption: "Plain, calm reading for everyday mail."
5. **Calendar, week view** — with a recurring event and the mini month. Caption: "Your calendar, in your time zone."
6. **Meeting invitation card** — an invitation shown in a message, not auto-added. Caption: "Invitations are never added behind your back."
7. **Command palette (Ctrl+K)** — open over the inbox. Caption: "Everything one shortcut away."
8. **Settings › Privacy & statistics** — the statistics switch and the list of the five fields. Caption: "Exactly what is sent, and one switch to stop it."

Optional: a Store hero/poster image (1920×1080 and 720×1080) built from the app icon on the app's dark background (`#050914`).
