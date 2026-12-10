/**
 * Runs before every desktop spec. The unit-test builder runs spec files without isolation
 * (`isolate: false`), so files that share a worker share one jsdom: whatever a test leaves in
 * local storage (the language preference, shell layout) would otherwise reach the next file,
 * and the result would depend on how many workers the machine gets and the file order.
 */
// jsdom has no canvas: without this stub every getContext() call logs "Not implemented". The
// animated background then draws nothing, as on a machine without graphics.
HTMLCanvasElement.prototype.getContext = (() =>
  null) as typeof HTMLCanvasElement.prototype.getContext;

beforeEach(() => {
  try {
    localStorage.clear();
  } catch {
    // No storage in this environment.
  }
  document.documentElement.lang = 'en';
});
