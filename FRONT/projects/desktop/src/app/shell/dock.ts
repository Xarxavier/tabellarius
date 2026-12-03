import { ChangeDetectionStrategy, Component, computed, inject, output } from '@angular/core';
import { Icon, Orb } from '@tab/ui';

import { MailStore } from '../mail/mail-store';
import { MailboxView } from '../mail/mailbox-view';
import { isRoleFolder, Scope } from '../mail/models';
import { I18n, TPipe } from '../i18n';
import { Vault } from '../vault/vault';
import { CalendarView } from '../calendar/calendar-view';
import { AppModule, ShellState } from './shell-state';

/** Left icon dock: compose, account orbs (with unread counts), settings and app lock. */
@Component({
  selector: 'tab-dock',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [Icon, Orb, TPipe],
  host: { class: 'glass', role: 'navigation', '[attr.aria-label]': 'dockLabel()' },
  template: `
    @let createLabel = (shell.module() === 'calendar' ? 'dock.newEvent' : 'dock.newMessage') | t;
    <button class="compose-orb" type="button" [attr.data-tip]="createLabel" [attr.aria-label]="createLabel" (click)="create()">
      <tab-icon name="plus" />
    </button>
    <div class="modules" role="group" [attr.aria-label]="'dock.modules' | t">
      <button class="icon-btn dock-icon" type="button" [attr.data-tip]="'dock.mail' | t" [attr.aria-label]="'dock.mail' | t" [attr.aria-pressed]="shell.module() === 'mail'" (click)="switchTo('mail')">
        <tab-icon name="mail" />
      </button>
      <button class="icon-btn dock-icon" type="button" [attr.data-tip]="'dock.calendar' | t" [attr.aria-label]="'dock.calendar' | t" [attr.aria-pressed]="shell.module() === 'calendar'" (click)="switchTo('calendar')">
        <tab-icon name="calendar" />
      </button>
    </div>
    <span class="dock-sep" aria-hidden="true"></span>
    <div class="dock-scopes">
      <tab-orb
        color="var(--hud-accent-1)"
        [label]="'dock.allAccountsLabel' | t"
        [tip]="('dock.allAccounts' | t) + ' · ' + ('dock.unified' | t)"
        [count]="view.badge('all', 'inbox')"
        [countLabel]="'dock.unread' | t: { n: view.badge('all', 'inbox') }"
        [current]="isCurrent('all')"
        (pressed)="open('all')"
      >
        <tab-icon name="layers" />
      </tab-orb>
      @for (account of store.accounts(); track account.id) {
        <tab-orb
          [color]="account.color"
          [label]="account.label + ', ' + account.email"
          [tip]="account.label + ' · ' + account.email"
          [count]="view.badge(account.id, 'inbox')"
          [countLabel]="'dock.unread' | t: { n: view.badge(account.id, 'inbox') }"
          [current]="isCurrent(account.id)"
          (pressed)="open(account.id)"
        >
          {{ account.label.charAt(0) }}
        </tab-orb>
      }
    </div>
    <div class="dock-foot">
      <button
        class="icon-btn dock-icon"
        type="button"
        [attr.data-tip]="'dock.settings' | t"
        [attr.aria-label]="'dock.settings' | t"
        [attr.aria-pressed]="shell.settingsOpen()"
        (click)="toggleSettings.emit()"
      >
        <tab-icon name="gear" />
      </button>
      <button
        class="icon-btn dock-icon vault"
        type="button"
        [attr.data-tip]="(vault.state() === 'locked' ? 'dock.vaultLocked' : 'dock.lockVault') | t"
        [attr.aria-label]="(vault.state() === 'locked' ? 'dock.vaultLocked' : 'dock.vaultUnlockedLockNow') | t"
        (click)="lock.emit()"
      >
        <tab-icon [name]="vault.state() === 'locked' ? 'lock' : 'unlock'" />
      </button>
    </div>
  `,
  styles: `
    :host {
      width: var(--hud-dock-width);
      flex: none;
      z-index: 5;
      border-radius: var(--hud-radius-xl);
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 10px;
      padding: 12px 0;
    }
    .dock-sep {
      width: 26px;
      height: 1px;
      background: var(--hud-line-2);
      flex: none;
    }
    .dock-scopes {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 12px;
    }
    .dock-foot {
      margin-top: auto;
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 6px;
    }
    .compose-orb {
      width: var(--hud-compose-orb);
      height: var(--hud-compose-orb);
      border-radius: 14px;
      border: 0;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: var(--hud-on-accent);
      background: linear-gradient(135deg, var(--hud-accent-1), var(--hud-accent-2));
      box-shadow:
        0 0 calc(var(--hud-glow) * 26px) color-mix(in srgb, var(--hud-accent-2) 40%, transparent),
        inset 0 1px 0 rgba(255, 255, 255, 0.4);
    }
    .compose-orb ::ng-deep .ico {
      stroke-width: 2.1;
    }
    .compose-orb:hover {
      filter: brightness(1.08);
    }
    .dock-icon {
      width: var(--hud-dock-icon);
      height: var(--hud-dock-icon);
      border-radius: 11px;
    }
    .dock-icon ::ng-deep .ico {
      width: var(--hud-icon);
      height: var(--hud-icon);
    }
    .modules {
      display: flex;
      flex-direction: column;
      gap: 4px;
      padding: 4px;
      border-radius: 16px;
      background: var(--hud-well);
      border: 1px solid var(--hud-line);
    }
    .modules .dock-icon {
      width: var(--hud-dock-icon);
      height: var(--hud-dock-icon);
      border-radius: 11px;
    }
    .modules [aria-pressed='true'] {
      color: var(--hud-accent-1);
      background: linear-gradient(135deg, color-mix(in srgb, var(--hud-accent-1) 20%, transparent), color-mix(in srgb, var(--hud-accent-2) 20%, transparent));
      box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--hud-accent-1) 38%, transparent);
    }
    .vault {
      color: var(--hud-accent-1);
    }
  `,
})
export class Dock {
  protected readonly store = inject(MailStore);
  protected readonly view = inject(MailboxView);
  protected readonly shell = inject(ShellState);
  protected readonly vault = inject(Vault);
  private readonly calendar = inject(CalendarView);
  private readonly i18n = inject(I18n);
  protected readonly dockLabel = computed(() => this.i18n.t('dock.label'));
  readonly toggleSettings = output<void>();
  readonly lock = output<void>();

  protected isCurrent(scope: Scope): boolean {
    return this.view.scope() === scope && !this.shell.settingsOpen();
  }

  protected open(scope: Scope): void {
    this.shell.settingsOpen.set(false);
    this.shell.module.set('mail');
    // A custom folder belongs to one account: another account opens on its inbox.
    const folder = this.view.folder();
    this.view.navigate(scope, isRoleFolder(folder) ? folder : 'inbox');
  }

  protected switchTo(module: AppModule): void {
    this.shell.settingsOpen.set(false);
    this.shell.module.set(module);
  }

  protected create(): void {
    if (this.shell.module() === 'calendar') this.calendar.createAt(this.calendar.anchor());
    else this.shell.openCompose();
  }
}
