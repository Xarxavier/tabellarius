import { CommandError, Unlisten } from '../tauri-bridge';

export interface Call {
  readonly command: string;
  readonly args: Record<string, unknown>;
}

type Handler = (args: Record<string, unknown>) => unknown;

/** Stand-in for `TauriBridge` in tests: scripted command answers, recorded calls, emitted events. */
export class FakeTauriBridge {
  readonly available = true;
  readonly calls: Call[] = [];
  readonly handlers: Record<string, Handler> = {};
  private readonly listeners = new Map<string, Set<(payload: unknown) => void>>();

  async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    this.calls.push({ command, args: args ?? {} });
    const handler = this.handlers[command];
    if (!handler) return undefined as T;
    return (await handler(args ?? {})) as T;
  }

  async invokeBytes<T>(
    command: string,
    bytes: Uint8Array,
    headers: Record<string, string>,
  ): Promise<T> {
    return this.invoke<T>(command, { bytes, headers });
  }

  async listen<T>(event: string, handler: (payload: T) => void): Promise<Unlisten> {
    const set = this.listeners.get(event) ?? new Set();
    const h = handler as (payload: unknown) => void;
    set.add(h);
    this.listeners.set(event, set);
    return () => set.delete(h);
  }

  emit(event: string, payload?: unknown): void {
    for (const handler of [...(this.listeners.get(event) ?? [])]) handler(payload);
  }

  listenerCount(event: string): number {
    return this.listeners.get(event)?.size ?? 0;
  }

  /** Makes a command reject the way the Rust side does. */
  fail(command: string, message: string): void {
    this.handlers[command] = () => {
      throw { code: 'tabTest', message } satisfies CommandError;
    };
  }

  callsOf(command: string): Record<string, unknown>[] {
    return this.calls.filter((c) => c.command === command).map((c) => c.args);
  }
}
