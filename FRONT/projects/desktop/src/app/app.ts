import {
  ChangeDetectionStrategy,
  Component,
  computed,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  signal,
  viewChild,
} from '@angular/core';
import { CommandPalette, Icon, PaletteItem, ToastHost, ToastService } from '@tab/ui';

import { AssistantPanel } from './assistant/assistant-panel';
import { CalendarPage } from './calendar/calendar-page';
import { CalendarStore, visibleOccurrences } from './calendar/calendar-store';
import { CALENDAR_VIEW_LABELS, CalendarView } from './calendar/calendar-view';
import { EventEditor } from './calendar/event-editor';
import { I18n, LANGUAGE_NAMES, MessageKey, TPipe } from './i18n';
import { DesktopBridge } from './desktop-bridge';
import { AddAccounts } from './mail/add-accounts';
import { Compose } from './mail/compose';
import { CLOCK, MailStore } from './mail/mail-store';
import { MailboxView } from './mail/mailbox-view';
import { FolderTree } from './mail/folder-tree';
import { MailActions } from './mail/mail-actions';
import { folderName } from './mail/mail-queries';
import { MessageList } from './mail/message-list';
import { ReadingSheet } from './mail/reading-sheet';
import { SyncService } from './mail/sync.service';
import { Appearance } from './shell/appearance';
import { Backdrop } from './shell/backdrop/backdrop';
import { KeyboardService } from './shell/keyboard.service';
import { buildPaletteEntries, PaletteCommand } from './shell/palette-items';
import { Settings } from './shell/settings';
import { MailNotifications } from './shell/mail-notifications.service';
import { MailOpenBanner } from './shell/mail-open-banner';
import { PointerRing } from './shell/pointer-ring';
import { ScopeOutline } from './shell/scope-outline';
import { AppModule, ShellState } from './shell/shell-state';
import { SnapMaximize } from './shell/snap-maximize';
import { SyncOverlay } from './shell/sync-overlay';
import { UpdateBanner } from './shell/update-banner';
import { UpdateService } from './shell/update.service';
import { WindowState } from './shell/window-state';
import { LockScreen } from './vault/lock-screen';
import { Vault } from './vault/vault';

/** Delay before the first sync, so the shell paints first. */
const FIRST_SYNC_DELAY_MS = 350;

/** What the content panel shows, in priority order: Settings, the add-account flow, a module. */
export type ShellView = 'settings' | 'addingAccount' | 'calendar' | 'mail';

/**
 * The desktop shell: animated background, title bar with the toolbar, sidebar (accounts and
 * folders) joined to the content panel by the scope outline, assistant and overlays.
 */
@Component({
  selector: 'tab-root',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [
    AddAccounts,
    AssistantPanel,
    Backdrop,
    CalendarPage,
    EventEditor,
    CommandPalette,
    Compose,
    Icon,
    LockScreen,
    MailOpenBanner,
    FolderTree,
    MessageList,
    PointerRing,
    ReadingSheet,
    ScopeOutline,
    Settings,
    SnapMaximize,
    SyncOverlay,
    ToastHost,
    TPipe,
    UpdateBanner,
  ],
  host: {
    // Maximized windows have square corners (see app.css).
    '[attr.data-maximized]': 'windowState.maximized() ? "" : null',
    // Accent of the scope on screen: the account's colour, the app accent for all accounts.
    '[style.--scope-accent]': 'scopeAccent()',
  },
  templateUrl: './app.html',
  styleUrl: './app.css',
})
export class App {
  protected readonly shell = inject(ShellState);
  protected readonly sync = inject(SyncService);
  protected readonly vault = inject(Vault);
  protected readonly windowState = inject(WindowState);
  private readonly store = inject(MailStore);
  protected readonly calendar = inject(CalendarView);
  private readonly calendarStore = inject(CalendarStore);
  private readonly view = inject(MailboxView);
  private readonly actions = inject(MailActions);
  protected readonly appearance = inject(Appearance);
  private readonly i18n = inject(I18n);
  private readonly toasts = inject(ToastService);
  private readonly bridge = inject(DesktopBridge);
  private readonly updates = inject(UpdateService);
  /** The running version, always shown next to the name in the title bar. */
  protected readonly appVersion = computed(() => this.updates.status()?.current ?? null);
  private readonly now = inject(CLOCK);
  private readonly host = inject(ElementRef<HTMLElement>);
  private readonly cmdButton = viewChild.required<ElementRef<HTMLButtonElement>>('cmd');
  private readonly assistantButton =
    viewChild.required<ElementRef<HTMLButtonElement>>('assistantBtn');
  protected readonly sideEl = viewChild('side', { read: ElementRef });
  protected readonly panelEl = viewChild.required<ElementRef<HTMLElement>>('panel');

  protected readonly paletteQuery = signal('');
  private paletteOpener: HTMLElement | null = null;

  private readonly paletteEntries = computed(() =>
    buildPaletteEntries(this.paletteQuery(), {
      accounts: this.store.accounts(),
      messages: this.store.messages(),
      folders: this.store.folders(),
      moveIds: this.view.checkedIds().length
        ? this.view.checkedIds()
        : this.view.selected()
          ? [this.view.selected()!.id]
          : [],
      now: this.now(),
      assistantOpen: this.shell.assistantOpen(),
      settingsOpen: this.shell.settingsOpen(),
      density: this.appearance.density(),
      module: this.shell.module(),
      upcoming: this.upcoming(),
      displayTz: this.calendar.displayTz(),
      i18n: this.i18n,
    }),
  );

  /** Next 60 days of events, for palette search. */
  private readonly upcoming = computed(() => {
    const now = this.now();
    return visibleOccurrences(
      this.calendarStore.events(),
      this.calendarStore.calendars(),
      now,
      new Date(now.getTime() + 60 * 86_400_000),
      this.calendar.displayTz(),
    );
  });
  protected readonly paletteItems = computed(() => this.paletteEntries().map((e) => e.item));

  /** The account's colour while one account is on screen, else the app accent. */
  protected readonly scopeAccent = computed(() => {
    const scope = this.view.scope();
    if (this.shell.module() === 'calendar' || scope === 'all') return null;
    return this.store.accounts().find((a) => a.id === scope)?.color ?? null;
  });

  /** The single source of truth for what the content panel shows (template, crumb, create). */
  protected readonly visibleView = computed<ShellView>(() => {
    if (this.shell.settingsOpen()) return 'settings';
    if (this.shell.addingAccount()) return 'addingAccount';
    return this.shell.module() === 'calendar' ? 'calendar' : 'mail';
  });

  /** Where the user is, beside the app name: "Work / Inbox", "Calendar / Week", "Settings". */
  protected readonly crumb = computed(() => {
    const t = (key: MessageKey) => this.i18n.t(key);
    const view = this.visibleView();
    if (view === 'settings') return t('toolbar.settings');
    if (view === 'addingAccount') return null;
    if (view === 'calendar') {
      return `${t('toolbar.calendar')} / ${t(CALENDAR_VIEW_LABELS[this.calendar.view()])}`;
    }
    const scope = this.view.scope();
    const folder = folderName(this.view.folder(), this.store.folders(), t);
    if (scope === 'all') return `${t('mail.list.allAccounts')} / ${folder}`;
    const account = this.store.accounts().find((a) => a.id === scope);
    return account ? `${account.label} / ${folder}` : folder;
  });

  protected readonly syncLabel = computed(() => {
    if (this.store.starting()) return this.i18n.t('shell.openingMail');
    if (this.sync.syncing()) return this.i18n.t('shell.syncing');
    const at = this.sync.lastSyncedAt();
    if (!at) return this.i18n.t('shell.notSynced');
    return this.i18n.t('shell.syncedAt', {
      t: this.i18n.dateFormat({ hour: '2-digit', minute: '2-digit' }).format(at),
    });
  });

  constructor() {
    // New-mail notifications: reports the inbox on screen, opens what a notification points to.
    inject(MailNotifications);
    const keyboard = inject(KeyboardService);
    const unregister = keyboard.register(
      { key: 'k', ctrl: true },
      () => (this.shell.paletteOpen() ? this.closePalette(true) : this.openPalette()),
      { inInputs: true },
    );
    // First run (no accounts yet): the add-account flow replaces the mail view.
    effect(() => {
      if (this.store.loaded() && !this.store.accounts().length) this.shell.addingAccount.set(true);
    });
    const reduced =
      typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
    const timer = setTimeout(
      async () => {
        await this.store.ready();
        if (this.store.accounts().length) void this.sync.start();
      },
      reduced ? 0 : FIRST_SYNC_DELAY_MS,
    );
    inject(DestroyRef).onDestroy(() => {
      unregister();
      clearTimeout(timer);
    });
  }

  protected openPalette(): void {
    if (this.vault.state() === 'locked' || this.shell.paletteOpen()) return;
    this.paletteOpener = document.activeElement as HTMLElement | null;
    this.paletteQuery.set('');
    // The palette searches upcoming events too.
    this.calendar.activate();
    this.shell.paletteOpen.set(true);
  }

  protected closePalette(restoreFocus: boolean): void {
    if (!this.shell.paletteOpen()) return;
    this.shell.paletteOpen.set(false);
    if (!restoreFocus) return;
    const opener = this.paletteOpener;
    if (opener && opener !== document.body && document.contains(opener)) opener.focus();
    else this.cmdButton().nativeElement.focus();
  }

  protected runPalette(item: PaletteItem): void {
    const entry = this.paletteEntries().find((e) => e.item.id === item.id);
    this.closePalette(false);
    if (entry) this.execute(entry.command);
    // Don't leave focus on something that just disappeared.
    requestAnimationFrame(() => {
      const active = document.activeElement as HTMLElement | null;
      if (!active || active === document.body || !document.contains(active)) this.focusList();
    });
  }

  private execute(command: PaletteCommand): void {
    switch (command.type) {
      case 'compose':
        this.shell.openCompose();
        break;
      case 'sync':
        void this.sync.start();
        break;
      case 'assistant':
        this.setAssistant(!this.shell.assistantOpen());
        break;
      case 'settings':
        this.toggleSettings();
        break;
      case 'density': {
        const density = this.appearance.toggleDensity();
        this.toasts.show(
          this.i18n.t('toast.density', { d: this.i18n.t(`settings.density.${density}`) }),
        );
        break;
      }
      case 'language': {
        this.i18n.setPreference(command.language);
        this.toasts.show(this.i18n.t('toast.language', { l: LANGUAGE_NAMES[command.language] }));
        break;
      }
      case 'lock':
        this.lockVault();
        break;
      case 'folder':
        this.shell.settingsOpen.set(false);
        this.shell.module.set('mail');
        this.view.navigate(command.scope, command.folder);
        break;
      case 'moveTo':
        this.actions.move(command.ids, command.folder);
        break;
      case 'message':
        this.shell.settingsOpen.set(false);
        this.shell.module.set('mail');
        this.view.goTo(command.id);
        break;
      case 'module':
        this.shell.settingsOpen.set(false);
        this.shell.module.set(command.module);
        break;
      case 'newEvent':
        this.shell.settingsOpen.set(false);
        this.shell.module.set('calendar');
        this.calendar.createAt(this.calendar.anchor());
        break;
      case 'today':
        this.shell.settingsOpen.set(false);
        this.shell.module.set('calendar');
        this.calendar.goToday();
        break;
      case 'calendarView':
        this.shell.settingsOpen.set(false);
        this.shell.module.set('calendar');
        this.calendar.setView(command.view);
        break;
      case 'event': {
        const occurrence = this.upcoming().find((o) => o.key === command.key);
        if (!occurrence) break;
        this.shell.settingsOpen.set(false);
        this.shell.module.set('calendar');
        this.calendar.goTo(this.calendar.dateOf(occurrence.start));
        this.calendar.editor.set({ mode: 'edit', occurrence });
        break;
      }
    }
  }

  /**
   * New event while the calendar is on screen, else a new message. Nothing while the add-account
   * flow is shown: it replaces both modules, so a composer or event sheet would open unseen.
   */
  protected create(): void {
    const view = this.visibleView();
    if (view === 'addingAccount') return;
    if (view === 'calendar') this.calendar.createAt(this.calendar.anchor());
    else this.shell.openCompose();
  }

  protected switchTo(module: AppModule): void {
    this.shell.settingsOpen.set(false);
    this.shell.module.set(module);
  }

  /** Leaving the add-account flow: bring the mail in if it never synced. */
  protected accountsDone(): void {
    this.shell.addingAccount.set(false);
    if (!this.sync.lastSyncedAt()) void this.sync.start();
  }

  protected setAssistant(open: boolean): void {
    this.shell.assistantOpen.set(open);
    if (!open) requestAnimationFrame(() => this.assistantButton().nativeElement.focus());
  }

  protected toggleSettings(): void {
    this.shell.settingsOpen.update((open) => !open);
  }

  protected lockVault(): void {
    this.closePalette(false);
    this.vault.lock();
  }

  protected afterUnlock(): void {
    requestAnimationFrame(() => this.focusList());
  }

  protected windowControl(action: 'minimize' | 'maximize' | 'close'): void {
    if (!this.bridge.available) {
      this.toasts.show(this.i18n.t('shell.windowControlsDesktopOnly'));
      return;
    }
    if (action === 'minimize') void this.bridge.minimize();
    else if (action === 'maximize') void this.bridge.toggleMaximize();
    else void this.bridge.close();
  }

  private focusList(): void {
    const root = this.host.nativeElement as HTMLElement;
    const target =
      root.querySelector<HTMLElement>('.card-main[tabindex="0"]') ?? this.cmdButton().nativeElement;
    target.focus();
  }
}
