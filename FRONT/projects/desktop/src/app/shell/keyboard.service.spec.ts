import { TestBed } from '@angular/core/testing';

import { KeyboardService, matchesShortcut, shortcutLabel } from './keyboard.service';

function press(key: string, init: KeyboardEventInit = {}, target: EventTarget = document.body): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
}

describe('matchesShortcut', () => {
  const base = { ctrlKey: false, metaKey: false, shiftKey: false, altKey: false };

  it('matches Ctrl or Cmd, case-insensitively, with exact modifiers', () => {
    expect(matchesShortcut({ ...base, key: 'k', ctrlKey: true }, { key: 'k', ctrl: true })).toBe(true);
    expect(matchesShortcut({ ...base, key: 'K', metaKey: true }, { key: 'k', ctrl: true })).toBe(true);
    expect(matchesShortcut({ ...base, key: 'k' }, { key: 'k', ctrl: true })).toBe(false);
    expect(matchesShortcut({ ...base, key: 'k', ctrlKey: true, shiftKey: true }, { key: 'k', ctrl: true })).toBe(false);
  });

  it('labels shortcuts', () => {
    expect(shortcutLabel({ key: 'k', ctrl: true })).toBe('Ctrl+K');
    expect(shortcutLabel({ key: 'Enter', ctrl: true, shift: true }, 'Control')).toBe('Control+Shift+Enter');
  });
});

describe('KeyboardService', () => {
  let keyboard: KeyboardService;

  beforeEach(() => {
    keyboard = TestBed.inject(KeyboardService);
  });

  it('leaves a key a focused component already handled alone', () => {
    let runs = 0;
    keyboard.register({ key: 'k', ctrl: true }, () => runs++, { inInputs: true });
    const editor = document.createElement('div');
    editor.contentEditable = 'true';
    document.body.appendChild(editor);
    editor.addEventListener('keydown', (e) => e.preventDefault());
    press('k', { ctrlKey: true }, editor);
    expect(runs).toBe(0);
    editor.remove();
    press('k', { ctrlKey: true });
    expect(runs).toBe(1);
  });

  it('runs a registered shortcut and prevents the default action', () => {
    let runs = 0;
    keyboard.register({ key: 'k', ctrl: true }, () => runs++);
    const event = press('k', { ctrlKey: true });
    expect(runs).toBe(1);
    expect(event.defaultPrevented).toBe(true);
    press('k');
    expect(runs).toBe(1);
  });

  it('ignores typing in text fields unless allowed', () => {
    const input = document.createElement('input');
    document.body.appendChild(input);
    let plain = 0;
    let anywhere = 0;
    keyboard.register({ key: 'j' }, () => plain++);
    keyboard.register({ key: 'k', ctrl: true }, () => anywhere++, { inInputs: true });
    press('j', {}, input);
    press('k', { ctrlKey: true }, input);
    expect(plain).toBe(0);
    expect(anywhere).toBe(1);
    input.remove();
  });

  it('prefers the latest registration and supports unregistering', () => {
    const calls: string[] = [];
    keyboard.register({ key: 'k', ctrl: true }, () => calls.push('first'));
    const off = keyboard.register({ key: 'k', ctrl: true }, () => calls.push('second'));
    press('k', { ctrlKey: true });
    off();
    press('k', { ctrlKey: true });
    expect(calls).toEqual(['second', 'first']);
  });
});
