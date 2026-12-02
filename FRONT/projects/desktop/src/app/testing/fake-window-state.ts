import { Injectable, signal } from '@angular/core';

import { WindowState } from '../shell/window-state';

/** Test window: maximized state set by the test. */
@Injectable()
export class FakeWindowState extends WindowState {
  readonly maximized = signal(false);
}
