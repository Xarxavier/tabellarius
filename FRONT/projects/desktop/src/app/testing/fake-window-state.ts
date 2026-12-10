import { Injectable, signal } from '@angular/core';

import { WindowState } from '../shell/window-state';

/** Test window: maximized and active state set by the test. */
@Injectable()
export class FakeWindowState extends WindowState {
  readonly maximized = signal(false);
  readonly active = signal(true);
}
