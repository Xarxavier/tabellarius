import { Draft } from '../mail-store';
import { DraftAutosaver } from './draft-autosaver';

const base: Draft = { accountId: 'acc', to: '', cc: '', subject: '', text: '' };

describe('DraftAutosaver', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('saves once after a quiet time and keeps the first id', async () => {
    const saved: Draft[] = [];
    const save = vi.fn(async (d: Draft) => {
      saved.push(d);
      return 'd1';
    });
    const autosaver = new DraftAutosaver(save, undefined, 1000);
    autosaver.schedule({ ...base, text: 'a' });
    autosaver.schedule({ ...base, text: 'ab' });
    await vi.advanceTimersByTimeAsync(999);
    expect(save).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(saved).toEqual([{ ...base, text: 'ab', draftId: undefined }]);
    expect(autosaver.id).toBe('d1');

    autosaver.schedule({ ...base, text: 'abc' });
    expect(await autosaver.flush()).toEqual({ id: 'd1', saved: true });
    expect(saved[1]).toEqual({ ...base, text: 'abc', draftId: 'd1' });
  });

  it('never overlaps saves and skips unchanged content', async () => {
    let release!: (id: string) => void;
    const save = vi.fn(
      (_: Draft) =>
        new Promise<string>((resolve) => {
          release = resolve;
        }),
    );
    const autosaver = new DraftAutosaver(save, undefined, 10);
    autosaver.schedule({ ...base, text: 'one' });
    await vi.advanceTimersByTimeAsync(10);
    autosaver.schedule({ ...base, text: 'two' });
    const done = autosaver.flush();
    await vi.advanceTimersByTimeAsync(0);
    expect(save).toHaveBeenCalledTimes(1);
    release('d7');
    await vi.advanceTimersByTimeAsync(0);
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1][0].draftId).toBe('d7');
    release('d7');
    expect(await done).toEqual({ id: 'd7', saved: true });

    autosaver.schedule({ ...base, text: 'two' });
    await autosaver.flush();
    expect(save).toHaveBeenCalledTimes(2);
  });

  it('restores: an opened draft keeps its id and is not saved again unchanged', async () => {
    const save = vi.fn(async () => 'd3');
    const autosaver = new DraftAutosaver(save, 'd3', 10);
    autosaver.markSaved({ ...base, text: 'x' });
    autosaver.schedule({ ...base, text: 'x' });
    await autosaver.flush();
    expect(save).not.toHaveBeenCalled();
    autosaver.schedule({ ...base, text: 'y' });
    await autosaver.flush();
    expect(save).toHaveBeenCalledWith({ ...base, text: 'y', draftId: 'd3' });
  });

  it('stops saving once sent or discarded', async () => {
    const save = vi.fn(async () => 'd1');
    const autosaver = new DraftAutosaver(save, undefined, 10);
    autosaver.schedule({ ...base, text: 'x' });
    await autosaver.stop();
    autosaver.schedule({ ...base, text: 'y' });
    await vi.advanceTimersByTimeAsync(50);
    expect(save).not.toHaveBeenCalled();
  });

  it('reports a failed save and retries it on the next flush', async () => {
    const save = vi.fn().mockRejectedValueOnce(new Error('disk')).mockResolvedValue('d2');
    const autosaver = new DraftAutosaver(save, undefined, 10);
    autosaver.schedule({ ...base, text: 'x' });
    expect(await autosaver.flush()).toEqual({ id: undefined, saved: false });
    expect(await autosaver.flush()).toEqual({ id: 'd2', saved: true });
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1][0]).toEqual({ ...base, text: 'x', draftId: undefined });
  });

  it('a newer change replaces the failed content', async () => {
    const save = vi.fn().mockRejectedValueOnce(new Error('disk')).mockResolvedValue('d2');
    const autosaver = new DraftAutosaver(save, undefined, 10);
    autosaver.schedule({ ...base, text: 'x' });
    await autosaver.flush();
    autosaver.schedule({ ...base, text: 'xy' });
    expect(await autosaver.flush()).toEqual({ id: 'd2', saved: true });
    expect(save).toHaveBeenLastCalledWith({ ...base, text: 'xy', draftId: undefined });
  });
});
