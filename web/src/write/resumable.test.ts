import { afterEach, describe, expect, it, vi } from 'vitest';
import { setPrefixForTest } from '../app/prefix';
import {
  BACKOFF_SECONDS,
  PIECE_SIZE,
  resumableSender,
  xhrWire,
  type PatchArgs,
  type ResumableRequest,
  type Wire,
  type WireResult,
  type WireTarget,
} from './resumable';

const res = (status: number, offset: number | null = null, body = ''): WireResult => ({ status, body, offset });

type Step = WireResult | 'hang' | ((a: PatchArgs, onSent: (n: number) => void) => WireResult | Promise<WireResult> | 'hang');

/** A wire that answers from scripts, in order, and records what it was asked. */
function scripted(patches: Step[], heads: (WireResult | 'hang')[] = []) {
  const log: string[] = [];
  const patched: PatchArgs[] = [];
  const headed: WireTarget[] = [];
  const deleted: WireTarget[] = [];
  const run = (step: Step | undefined, a: PatchArgs | null, onSent: (n: number) => void) => {
    let aborted!: () => void;
    const gone = new Promise<WireResult>((ok) => (aborted = () => ok(res(-1))));
    const r = typeof step === 'function' ? step(a!, onSent) : step;
    if (!r) throw new Error('script ran out');
    return { abort: aborted, done: r === 'hang' ? gone : Promise.race([Promise.resolve(r), gone]) };
  };
  const wire: Wire = {
    patch(a, onSent) {
      log.push(`PATCH ${a.offset}`);
      patched.push(a);
      return run(patches.shift(), a, onSent);
    },
    head(a) {
      log.push('HEAD');
      headed.push(a);
      return run(heads.shift(), null, () => undefined);
    },
    async del(a) {
      log.push('DELETE');
      deleted.push(a);
    },
  };
  return { wire, log, patched, headed, deleted };
}

const uploadToken = '0123456789abcdef';
const file = (text: string) => new Blob([text]);
const request = (text = '0123456789', extra: Partial<ResumableRequest> = {}): ResumableRequest => ({
  dir: '/in box/',
  name: 'a b.txt',
  onConflict: 'fail',
  file: file(text),
  token: uploadToken,
  ...extra,
});
const instant = () => vi.fn((_ms: number) => Promise.resolve());

afterEach(() => {
  vi.useRealTimers();
  setPrefixForTest('');
});

describe('resumableSender', () => {
  it('sends a file that fits in one piece in one PATCH and no HEAD', async () => {
    const { wire, log, patched } = scripted([res(200, 10, '{"name":"a"}')]);
    const send = resumableSender({ wire, sleep: instant() });
    const t = send(request(), () => undefined);
    expect(await t.done).toEqual({ status: 200, body: '{"name":"a"}' });
    expect(log).toEqual(['PATCH 0']);
    expect(patched[0]).toMatchObject({ offset: 0, length: 10, token: uploadToken, dir: '/in box/', name: 'a b.txt' });
    expect(await patched[0].body.text()).toBe('0123456789');
  });

  it('after a network error, asks with HEAD and PATCHes the right slice', async () => {
    const { wire, log, patched, headed } = scripted([res(0), res(200, 10)], [res(204, 4)]);
    const sleep = instant();
    const send = resumableSender({ wire, sleep });
    const t = send(request(), () => undefined);
    expect(await t.done).toEqual({ status: 200, body: '' });
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 4']);
    expect(sleep).toHaveBeenCalledWith(1000);
    expect(patched[1]).toMatchObject({ offset: 4, length: 10 });
    expect(await patched[1].body.text()).toBe('456789');
    expect(headed[0]).toMatchObject({ dir: '/in box/', name: 'a b.txt', token: uploadToken });
  });

  it('reports progress as the offset plus the bytes sent, and flags resuming', async () => {
    const progress = vi.fn();
    const state = vi.fn();
    const { wire } = scripted(
      [
        res(0),
        (_a, onSent) => {
          onSent(3);
          return res(200, 10);
        },
      ],
      [res(204, 4)],
    );
    const send = resumableSender({ wire, sleep: instant() });
    await send(request(), progress, state).done;
    expect(progress).toHaveBeenCalledWith(4);
    expect(progress).toHaveBeenCalledWith(7);
    expect(state.mock.calls).toEqual([[true], [false]]);
  });

  it('continues after a 204 below the size', async () => {
    const { wire, log } = scripted([res(204, 6), res(200, 10)]);
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 6']);
  });

  it('re-syncs at once on a 409 with an offset', async () => {
    const { wire, log, patched } = scripted([res(409, 7), res(200, 10)]);
    const sleep = instant();
    const t = resumableSender({ wire, sleep })(request(), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 7']);
    expect(await patched[1].body.text()).toBe('789');
    expect(sleep).not.toHaveBeenCalled();
  });

  it('hands a 409 without an offset to the queue', async () => {
    const { wire, log } = scripted([res(409, null, '{"message":"exists"}')]);
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
    expect(await t.done).toEqual({ status: 409, body: '{"message":"exists"}' });
    expect(log).toEqual(['PATCH 0']);
  });

  it('stops following 409 offsets after 5 in a row, and does not call that a name conflict', async () => {
    const { wire, log } = scripted(Array.from({ length: 7 }, () => res(409, 3)));
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
    const r = await t.done;
    expect(r.status).not.toBe(409);
    expect(JSON.parse(r.body).message).toMatch(/out of step/);
    expect(log).toHaveLength(7);
  });

  it('counts re-syncs only while the offset makes no progress', async () => {
    // Eight 409s, each further along: more than 5 in all, none without progress.
    const size = 20;
    const patches = Array.from({ length: 8 }, (_, i) => res(409, i + 1));
    patches.push(res(200, size));
    const { wire, log } = scripted(patches);
    const t = resumableSender({ wire, sleep: instant() })(request('x'.repeat(size)), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(log).toHaveLength(9);
  });

  it('a HEAD that moves the offset clears the re-sync count', async () => {
    const patches = [
      ...Array.from({ length: 6 }, () => res(409, 1)),
      res(0),
      ...Array.from({ length: 5 }, () => res(409, 6)),
      res(200, 10),
    ];
    const { wire } = scripted(patches, [res(204, 6)]);
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
    expect((await t.done).status).toBe(200);
  });

  it('fails, not a name conflict, when a 409 offset is past the file', async () => {
    const { wire } = scripted([res(409, 99)]);
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
    const r = await t.done;
    expect(r.status).not.toBe(409);
    expect(JSON.parse(r.body).message).toMatch(/more bytes/);
  });

  it('hands other errors straight to the queue', async () => {
    for (const status of [400, 403, 413, 500]) {
      const { wire, log } = scripted([res(status, null, 'x')]);
      const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
      expect(await t.done).toEqual({ status, body: 'x' });
      expect(log).toEqual(['PATCH 0']);
    }
  });

  it('retries on 408, 429, 499, 502, 503 and 504', async () => {
    for (const status of [408, 429, 499, 502, 503, 504]) {
      const { wire, log } = scripted([res(status), res(200, 10)], [res(204, 0)]);
      const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
      expect((await t.done).status).toBe(200);
      expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 0']);
    }
  });

  it('backs off 1, 2, 4, 8, 15, 30, then 30 seconds', async () => {
    const { wire } = scripted(
      [...Array.from({ length: 9 }, () => res(0)), res(200, 10)],
      Array.from({ length: 9 }, () => res(204, 0)),
    );
    const sleep = instant();
    const t = resumableSender({ wire, sleep, maxFailures: 20 })(request(), () => undefined);
    await t.done;
    expect(BACKOFF_SECONDS).toEqual([1, 2, 4, 8, 15, 30]);
    expect(sleep.mock.calls.map((c) => c[0])).toEqual([1, 2, 4, 8, 15, 30, 30, 30, 30].map((s) => s * 1000));
  });

  it('cuts the wait short when the browser comes back online', async () => {
    const { wire, log } = scripted([res(0), res(200, 10)], [res(204, 0)]);
    const sleep = vi.fn(() => new Promise<void>(() => undefined));
    const t = resumableSender({ wire, sleep })(request(), () => undefined);
    await vi.waitFor(() => expect(sleep).toHaveBeenCalledTimes(1));
    expect(log).toEqual(['PATCH 0']);
    window.dispatchEvent(new Event('online'));
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 0']);
  });

  it('gives up after 10 failures in a row with no progress', async () => {
    const { wire, log } = scripted(
      Array.from({ length: 10 }, () => res(0)),
      Array.from({ length: 9 }, () => res(204, 0)),
    );
    const state = vi.fn();
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined, state);
    expect(await t.done).toEqual({ status: 0, body: '' });
    expect(log.filter((l) => l.startsWith('PATCH'))).toHaveLength(10);
    expect(state).toHaveBeenLastCalledWith(false);
  });

  it('resets the failure count when the offset advances', async () => {
    const fails = Array.from({ length: 12 }, () => res(0));
    const { wire } = scripted(
      [...fails, res(200, 12)],
      // Every HEAD finds two more bytes than before, so no run of failures reaches 10.
      Array.from({ length: 12 }, (_, i) => res(204, (i + 1) * 1)),
    );
    const t = resumableSender({ wire, sleep: instant() })(request('x'.repeat(12)), () => undefined);
    expect((await t.done).status).toBe(200);
  });

  it('starts with a HEAD when resume is set', async () => {
    const { wire, log, patched } = scripted([res(200, 10)], [res(204, 6)]);
    const t = resumableSender({ wire, sleep: instant() })(request('0123456789', { resume: true }), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['HEAD', 'PATCH 6']);
    expect(await patched[0].body.text()).toBe('6789');
  });

  it('sends an empty completing PATCH when HEAD reports the full size', async () => {
    const { wire, log, patched } = scripted([res(200, 10, '{"name":"a"}')], [res(204, 10)]);
    const t = resumableSender({ wire, sleep: instant() })(request('0123456789', { resume: true }), () => undefined);
    expect(await t.done).toEqual({ status: 200, body: '{"name":"a"}' });
    expect(log).toEqual(['HEAD', 'PATCH 10']);
    expect(patched[0].body.size).toBe(0);
    expect(patched[0]).toMatchObject({ offset: 10, length: 10 });
  });

  it('sends a zero-byte file as one empty PATCH, whatever the piece size', async () => {
    const { wire, log, patched } = scripted([res(200, 0)]);
    const t = resumableSender({ wire, sleep: instant(), pieceSize: 4 })(request(''), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0']);
    expect(patched[0].body.size).toBe(0);
  });

  it('hands a HEAD error to the queue', async () => {
    const { wire } = scripted([], [res(403, null, 'no')]);
    const t = resumableSender({ wire, sleep: instant() })(request('abc', { resume: true }), () => undefined);
    expect(await t.done).toEqual({ status: 403, body: 'no' });
  });

  it('passes onConflict through', async () => {
    const { wire, patched } = scripted([res(200, 3)]);
    await resumableSender({ wire })(request('abc', { onConflict: 'rename' }), () => undefined).done;
    expect(patched[0].onConflict).toBe('rename');
  });

  it('abort stops the request, sends DELETE and resolves with -1', async () => {
    const { wire, log, deleted } = scripted(['hang']);
    const t = resumableSender({ wire, sleep: instant() })(request(), () => undefined);
    t.abort();
    expect(await t.done).toEqual({ status: -1, body: '' });
    expect(log).toEqual(['PATCH 0', 'DELETE']);
    expect(deleted[0]).toMatchObject({ name: 'a b.txt', token: uploadToken });
  });

  it('abort during the wait stops the retry', async () => {
    const { wire, log } = scripted([res(0)]);
    const sleep = vi.fn(() => new Promise<void>(() => undefined));
    const t = resumableSender({ wire, sleep })(request(), () => undefined);
    await vi.waitFor(() => expect(sleep).toHaveBeenCalled());
    t.abort();
    expect(await t.done).toEqual({ status: -1, body: '' });
    expect(log).toEqual(['PATCH 0', 'DELETE']);
  });

  it('aborts a PATCH that stalls while sending, then retries', async () => {
    vi.useFakeTimers();
    const { wire, log } = scripted(
      [
        (_a, onSent) => {
          onSent(2);
          return 'hang';
        },
        res(200, 10),
      ],
      [res(204, 0)],
    );
    const t = resumableSender({ wire, sleep: instant(), stallMs: 30_000 })(request(), () => undefined);
    await vi.advanceTimersByTimeAsync(29_000);
    expect(log).toEqual(['PATCH 0']);
    await vi.advanceTimersByTimeAsync(2_000);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 0']);
  });

  it('does not run the stall watchdog once every byte is sent, but waits responseMs for the answer', async () => {
    vi.useFakeTimers();
    const { wire, log } = scripted(
      [
        (_a, onSent) => {
          onSent(10);
          return 'hang';
        },
        res(200, 10),
      ],
      [res(204, 10)],
    );
    const t = resumableSender({ wire, sleep: instant(), stallMs: 1000, responseMs: 120_000 })(
      request(),
      () => undefined,
    );
    await vi.advanceTimersByTimeAsync(119_000);
    expect(log).toEqual(['PATCH 0']);
    await vi.advanceTimersByTimeAsync(2_000);
    // The silent request was dropped as a network error: HEAD, then the empty completing PATCH.
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 10']);
  });

  it('gives a HEAD that never answers headMs, then tries again', async () => {
    vi.useFakeTimers();
    const { wire, log } = scripted([res(200, 10)], ['hang', res(204, 0)]);
    const t = resumableSender({ wire, sleep: instant(), headMs: 30_000 })(
      request('0123456789', { resume: true }),
      () => undefined,
    );
    await vi.advanceTimersByTimeAsync(29_000);
    expect(log).toEqual(['HEAD']);
    await vi.advanceTimersByTimeAsync(2_000);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['HEAD', 'HEAD', 'PATCH 0']);
  });

  it('aborts the request in flight when the browser comes back online', async () => {
    const { wire, log } = scripted([res(200, 10)], ['hang', res(204, 0)]);
    const t = resumableSender({ wire, sleep: instant() })(request('0123456789', { resume: true }), () => undefined);
    await vi.waitFor(() => expect(log).toEqual(['HEAD']));
    window.dispatchEvent(new Event('online'));
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['HEAD', 'HEAD', 'PATCH 0']);
  });
});

describe('resumableSender resuming an earlier upload', () => {
  /** Records the callbacks and the requests in one list, in order. */
  async function run(patches: Step[], heads: WireResult[], resume = true) {
    const { wire, log } = scripted(patches, heads);
    const onState = vi.fn((v: boolean) => void log.push(`state ${v}`));
    const onResumed = vi.fn((held: number) => void log.push(`resumed ${held}`));
    const send = resumableSender({ wire, sleep: instant() });
    const r = await send(request(undefined, { resume }), () => undefined, onState, onResumed).done;
    return { r, log, onState, onResumed };
  }
  const flows = (_a: PatchArgs, onSent: (n: number) => void) => {
    onSent(1);
    return res(200, 10);
  };

  it('flags resuming until bytes flow and reports the held bytes once, before the first PATCH', async () => {
    const { log, onResumed } = await run([flows], [res(204, 4)]);
    expect(log).toEqual(['state true', 'HEAD', 'resumed 4', 'PATCH 4', 'state false']);
    expect(onResumed).toHaveBeenCalledOnce();
  });

  it('starts from zero without an error when the server holds nothing', async () => {
    const { r, log } = await run([res(200, 10, 'ok')], [res(204, 0)]);
    expect(r).toEqual({ status: 200, body: 'ok' });
    expect(log).toEqual(['state true', 'HEAD', 'resumed 0', 'PATCH 0', 'state false']);
  });

  it('completes an upload the server holds in full', async () => {
    const { r, log, onState } = await run([res(200, 10)], [res(204, 10)]);
    expect(r.status).toBe(200);
    expect(log).toEqual(['state true', 'HEAD', 'resumed 10', 'PATCH 10', 'state false']);
    expect(onState).toHaveBeenLastCalledWith(false);
  });

  it('says nothing of held bytes without resume, even when a failure leads to a HEAD', async () => {
    const { log, onResumed } = await run([res(0), res(200, 10)], [res(204, 4)], false);
    expect(onResumed).not.toHaveBeenCalled();
    expect(log).toEqual(['PATCH 0', 'state true', 'HEAD', 'PATCH 4', 'state false']);
  });

  it('reports the offset of the first HEAD that answers, and only that one', async () => {
    const { onResumed } = await run([res(0), res(200, 10)], [res(0), res(204, 4), res(204, 7)]);
    expect(onResumed.mock.calls).toEqual([[4]]);
  });
});

describe('resumableSender in pieces', () => {
  const pieces = (wire: Wire, extra: Parameters<typeof resumableSender>[0] = {}) =>
    resumableSender({ wire, sleep: instant(), pieceSize: 4, ...extra });
  const bodies = (patched: PatchArgs[]) => Promise.all(patched.map((p) => p.body.text()));
  /** A step that reports `sent` bytes of its body and never answers. */
  const hangAfter =
    (sent: number): Step =>
    (_a, onSent) => {
      onSent(sent);
      return 'hang';
    };

  it('sends a larger file as sequential PATCHes, each from the offset the server answered', async () => {
    const { wire, log, patched } = scripted([res(204, 4), res(204, 8), res(200, 10, '{"name":"a"}')]);
    const t = pieces(wire)(request('0123456789', { onConflict: 'overwrite' }), () => undefined);
    expect(await t.done).toEqual({ status: 200, body: '{"name":"a"}' });
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'PATCH 8']);
    expect(await bodies(patched)).toEqual(['0123', '4567', '89']);
    for (const p of patched) expect(p).toMatchObject({ length: 10, token: uploadToken, onConflict: 'overwrite' });
  });

  it('defaults to 8 MiB pieces', async () => {
    expect(PIECE_SIZE).toBe(8 * 1024 * 1024);
    const size = PIECE_SIZE + 1;
    const { wire, patched } = scripted([res(204, PIECE_SIZE), res(200, size)]);
    const big = request('', { file: new Blob([new Uint8Array(size)]) });
    expect((await resumableSender({ wire, sleep: instant() })(big, () => undefined).done).status).toBe(200);
    expect(patched.map((p) => p.body.size)).toEqual([PIECE_SIZE, 1]);
  });

  it('ends on the last full piece without an extra empty PATCH', async () => {
    const two = scripted([res(204, 4), res(200, 8)]);
    expect((await pieces(two.wire)(request('01234567'), () => undefined).done).status).toBe(200);
    expect(two.log).toEqual(['PATCH 0', 'PATCH 4']);
    const one = scripted([res(200, 4)]);
    expect((await pieces(one.wire)(request('0123'), () => undefined).done).status).toBe(200);
    expect(one.log).toEqual(['PATCH 0']);
  });

  it("cuts the next piece from the server's offset, not from the end of the piece it sent", async () => {
    const { wire, log, patched } = scripted([res(204, 3), res(204, 7), res(200, 10)]);
    expect((await pieces(wire)(request(), () => undefined).done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 3', 'PATCH 7']);
    expect(await patched[1].body.text()).toBe('3456');
  });

  it('after a failure in the middle of a file, asks with HEAD and continues from that offset', async () => {
    const { wire, log, patched } = scripted([res(204, 4), res(0), res(200, 10)], [res(204, 6)]);
    expect((await pieces(wire)(request(), () => undefined).done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'HEAD', 'PATCH 6']);
    expect(await patched[2].body.text()).toBe('6789');
  });

  it('after a 499 in the middle of a file, continues from the offset the server holds', async () => {
    const { wire, log, patched } = scripted([res(204, 4), res(499), res(200, 10)], [res(204, 7)]);
    const sleep = instant();
    expect((await pieces(wire, { sleep })(request(), () => undefined).done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'HEAD', 'PATCH 7']);
    expect(await patched[2].body.text()).toBe('789');
    expect(sleep.mock.calls).toEqual([[1000]]);
  });

  it('gives up when stored pieces keep being taken back by a 409', async () => {
    // Each piece is stored, and the next one finds the server back at 0.
    const rounds = Array.from({ length: 20 }, () => [res(204, 4), res(409, 0)]).flat();
    const { wire, log } = scripted(rounds);
    const r = await pieces(wire)(request(), () => undefined).done;
    expect(JSON.parse(r.body).message).toMatch(/out of step/);
    expect(log).toHaveLength(12);
  });

  it('counts a 409 that only returns to where the upload has already been', async () => {
    const swings = Array.from({ length: 20 }, () => [res(409, 0), res(409, 4)]).flat();
    const { wire, log } = scripted([res(204, 4), ...swings]);
    const r = await pieces(wire)(request(), () => undefined).done;
    expect(JSON.parse(r.body).message).toMatch(/out of step/);
    expect(log).toHaveLength(7);
  });

  it('gives up when stored pieces keep being gone at the HEAD after a failure', async () => {
    const rounds = Array.from({ length: 20 }, () => [res(204, 4), res(0)]).flat();
    const { wire, log } = scripted(
      rounds,
      Array.from({ length: 20 }, () => res(204, 0)),
    );
    expect(await pieces(wire)(request(), () => undefined).done).toEqual({ status: 0, body: '' });
    expect(log.filter((l) => l === 'PATCH 4')).toHaveLength(10);
  });

  it('follows a 409 offset in the middle of a file, also backwards', async () => {
    const { wire, log, patched } = scripted([res(204, 4), res(409, 2), res(204, 6), res(200, 10)]);
    const sleep = instant();
    expect((await pieces(wire, { sleep })(request(), () => undefined).done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'PATCH 2', 'PATCH 6']);
    expect(await patched[2].body.text()).toBe('2345');
    expect(sleep).not.toHaveBeenCalled();
  });

  it('starts with a HEAD when resume is set and continues in pieces', async () => {
    const { wire, log, patched } = scripted([res(204, 9), res(200, 10)], [res(204, 6)]);
    const t = pieces(wire, { pieceSize: 3 })(request('0123456789', { resume: true }), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['HEAD', 'PATCH 6', 'PATCH 9']);
    expect(await bodies(patched)).toEqual(['678', '9']);
  });

  it('progress rises through piece boundaries and never steps back', async () => {
    const piece =
      (answer: WireResult, ...sent: number[]): Step =>
      (_a, onSent) => {
        sent.forEach(onSent);
        return answer;
      };
    const { wire } = scripted([piece(res(204, 4), 2, 4), piece(res(204, 8), 2, 4), piece(res(200, 10), 2)]);
    const seen: number[] = [];
    await pieces(wire)(request(), (n) => seen.push(n)).done;
    expect(seen).toEqual([...seen].sort((a, b) => a - b));
    expect(seen).toContain(4);
    expect(seen).toContain(8);
    expect(seen.at(-1)).toBe(10);
  });

  it('clamps bytes sent to the piece and ignores reports after the request ended', async () => {
    let late!: (n: number) => void;
    const { wire } = scripted([
      (_a, onSent) => {
        late = onSent;
        onSent(99);
        return res(204, 4);
      },
      () => {
        late(3);
        return res(204, 8);
      },
      res(200, 10),
    ]);
    const progress = vi.fn();
    await pieces(wire)(request(), progress).done;
    expect(progress.mock.calls).toEqual([[4], [4], [8]]);
  });

  it('does not flag resuming at a piece boundary', async () => {
    const flowing =
      (answer: WireResult): Step =>
      (a, onSent) => {
        onSent(a.body.size);
        return answer;
      };
    const clean = scripted([flowing(res(204, 4)), flowing(res(204, 8)), flowing(res(200, 10))]);
    const quiet = vi.fn();
    await pieces(clean.wire)(request(), () => undefined, quiet).done;
    expect(quiet).not.toHaveBeenCalled();

    const broken = scripted(
      [flowing(res(204, 4)), res(0), flowing(res(204, 8)), flowing(res(200, 10))],
      [res(204, 4)],
    );
    const state = vi.fn();
    expect((await pieces(broken.wire)(request(), () => undefined, state).done).status).toBe(200);
    expect(state.mock.calls).toEqual([[true], [false]]);
  });

  it('a stored piece clears the failure count and restarts the backoff', async () => {
    const { wire } = scripted(
      [res(0), res(0), res(204, 4), res(0), res(0), res(204, 8), res(0), res(0), res(200, 12)],
      [0, 0, 4, 4, 8, 8].map((at) => res(204, at)),
    );
    const sleep = instant();
    const t = pieces(wire, { sleep, maxFailures: 3 })(request('x'.repeat(12)), () => undefined);
    expect((await t.done).status).toBe(200);
    expect(sleep.mock.calls.map((c) => c[0])).toEqual([1000, 2000, 1000, 2000, 1000, 2000]);
  });

  it('gives up after maxFailures in a row on one piece and frees nothing', async () => {
    const { wire, log } = scripted(
      [res(204, 4), ...Array.from({ length: 10 }, () => res(0))],
      Array.from({ length: 9 }, () => res(204, 4)),
    );
    expect(await pieces(wire)(request(), () => undefined).done).toEqual({ status: 0, body: '' });
    expect(log.filter((l) => l === 'PATCH 4')).toHaveLength(10);
    expect(log).not.toContain('DELETE');
  });

  it('a stored piece clears the re-sync count', async () => {
    const stuck = (at: number) => Array.from({ length: 4 }, () => res(409, at));
    const { wire, log } = scripted([...stuck(0), res(204, 4), ...stuck(4), res(204, 8), res(200, 10)]);
    expect((await pieces(wire)(request(), () => undefined).done).status).toBe(200);
    expect(log).toHaveLength(11);
  });

  it('runs the stall watchdog on every piece', async () => {
    vi.useFakeTimers();
    const { wire, log } = scripted([res(204, 4), hangAfter(1), res(204, 9), res(200, 10)], [res(204, 5)]);
    const t = pieces(wire, { stallMs: 30_000 })(request(), () => undefined);
    await vi.advanceTimersByTimeAsync(29_000);
    expect(log).toEqual(['PATCH 0', 'PATCH 4']);
    await vi.advanceTimersByTimeAsync(2_000);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'HEAD', 'PATCH 5', 'PATCH 9']);
  });

  it('does not count a piece that has not started sending as stalled', async () => {
    vi.useFakeTimers();
    // The request waits a minute for a free connection, then goes through.
    const queued: Step = (a, onSent) =>
      new Promise((ok) =>
        setTimeout(() => {
          onSent(a.body.size);
          ok(res(204, 8));
        }, 60_000),
      );
    const { wire, log } = scripted([res(204, 4), queued, res(200, 10)]);
    const t = pieces(wire, { stallMs: 1000, responseMs: 120_000 })(request(), () => undefined);
    await vi.advanceTimersByTimeAsync(61_000);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'PATCH 8']);
  });

  it('drops a piece that never starts sending after responseMs', async () => {
    vi.useFakeTimers();
    const { wire, log } = scripted(['hang', res(200, 10)], [res(204, 8)]);
    const t = pieces(wire, { stallMs: 1000, responseMs: 120_000 })(request(), () => undefined);
    await vi.advanceTimersByTimeAsync(119_000);
    expect(log).toEqual(['PATCH 0']);
    await vi.advanceTimersByTimeAsync(2_000);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 8']);
  });

  it('waits responseMs for a piece that is all sent, then asks where the upload stands', async () => {
    vi.useFakeTimers();
    const { wire, log } = scripted([hangAfter(4), res(204, 8), res(200, 10)], [res(204, 4)]);
    const t = pieces(wire, { stallMs: 1000, responseMs: 120_000 })(request(), () => undefined);
    await vi.advanceTimersByTimeAsync(119_000);
    expect(log).toEqual(['PATCH 0']);
    await vi.advanceTimersByTimeAsync(2_000);
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 4', 'PATCH 8']);
  });

  it('gives the last piece responseMs to finish the file', async () => {
    vi.useFakeTimers();
    const { wire, log, patched } = scripted(
      [res(204, 4), res(204, 8), hangAfter(2), res(200, 10, '{"name":"a"}')],
      [res(204, 10)],
    );
    const t = pieces(wire, { stallMs: 1000, responseMs: 120_000 })(request(), () => undefined);
    await vi.advanceTimersByTimeAsync(119_000);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'PATCH 8']);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(await t.done).toEqual({ status: 200, body: '{"name":"a"}' });
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'PATCH 8', 'HEAD', 'PATCH 10']);
    expect(patched[3].body.size).toBe(0);
  });

  it("an online event aborts the piece in flight and the upload continues from the server's offset", async () => {
    const { wire, log } = scripted([res(204, 4), 'hang', res(204, 9), res(200, 10)], [res(204, 5)]);
    const t = pieces(wire)(request(), () => undefined);
    await vi.waitFor(() => expect(log).toEqual(['PATCH 0', 'PATCH 4']));
    window.dispatchEvent(new Event('online'));
    expect((await t.done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'HEAD', 'PATCH 5', 'PATCH 9']);
  });

  it('abort in the middle of a file stops the pieces and sends one DELETE', async () => {
    const { wire, log } = scripted([res(204, 4), 'hang']);
    const t = pieces(wire)(request(), () => undefined);
    await vi.waitFor(() => expect(log).toEqual(['PATCH 0', 'PATCH 4']));
    t.abort();
    expect(await t.done).toEqual({ status: -1, body: '' });
    expect(log).toEqual(['PATCH 0', 'PATCH 4', 'DELETE']);
  });

  it('a 2xx without Upload-Offset finishes the file only on the piece that reaches the end', async () => {
    const body = '{"name":"a"}';
    const { wire, log } = scripted(
      [res(200, null, body), res(204, 4), res(204, 8), res(200, null, body)],
      [res(204, 0)],
    );
    const sleep = instant();
    expect(await pieces(wire, { sleep })(request(), () => undefined).done).toEqual({ status: 200, body });
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 0', 'PATCH 4', 'PATCH 8']);
    expect(sleep).toHaveBeenCalledTimes(1);
  });

  it('a 204 without Upload-Offset on a piece is a failure, then HEAD', async () => {
    const { wire, log } = scripted([res(204, null), res(204, 8), res(200, 10)], [res(204, 4)]);
    const sleep = instant();
    expect((await pieces(wire, { sleep })(request(), () => undefined).done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'HEAD', 'PATCH 4', 'PATCH 8']);
    expect(sleep).toHaveBeenCalledTimes(1);
  });

  it('a 2xx whose Upload-Offset did not move forward is a failure, then HEAD', async () => {
    for (const held of [4, 2]) {
      const { wire, log } = scripted([res(204, 4), res(204, held), res(204, 9), res(200, 10)], [res(204, 5)]);
      const sleep = instant();
      expect((await pieces(wire, { sleep })(request(), () => undefined).done).status).toBe(200);
      expect(log).toEqual(['PATCH 0', 'PATCH 4', 'HEAD', 'PATCH 5', 'PATCH 9']);
      expect(sleep.mock.calls).toEqual([[1000]]);
    }
  });

  it('hands a 409 without an offset on a later piece to the queue', async () => {
    const { wire, log } = scripted([res(204, 4), res(409, null, '{"message":"exists"}')]);
    const t = pieces(wire)(request(), () => undefined);
    expect(await t.done).toEqual({ status: 409, body: '{"message":"exists"}' });
    expect(log).toEqual(['PATCH 0', 'PATCH 4']);
  });

  it('hands other errors on a later piece straight to the queue', async () => {
    for (const status of [403, 413, 500]) {
      const { wire, log } = scripted([res(204, 4), res(status, null, 'x')]);
      expect(await pieces(wire)(request(), () => undefined).done).toEqual({ status, body: 'x' });
      expect(log).toEqual(['PATCH 0', 'PATCH 4']);
    }
  });

  it('treats a piece size below 1 as 1', async () => {
    const { wire, log, patched } = scripted([res(204, 1), res(200, 2)]);
    expect((await pieces(wire, { pieceSize: 0 })(request('ab'), () => undefined).done).status).toBe(200);
    expect(log).toEqual(['PATCH 0', 'PATCH 1']);
    expect(await bodies(patched)).toEqual(['a', 'b']);
  });
});

describe('xhrWire', () => {
  class FakeXhr {
    static last: FakeXhr;
    method = '';
    url = '';
    headers: Record<string, string> = {};
    sent: unknown;
    status = 0;
    responseText = '';
    reply: Record<string, string> = {};
    upload: { onprogress?: (e: { loaded: number }) => void } = {};
    onload?: () => void;
    onerror?: () => void;
    onabort?: () => void;
    constructor() {
      FakeXhr.last = this;
    }
    open(m: string, u: string) {
      this.method = m;
      this.url = u;
    }
    setRequestHeader(k: string, v: string) {
      this.headers[k] = v;
    }
    getResponseHeader(k: string) {
      return this.reply[k] ?? null;
    }
    send(b: unknown) {
      this.sent = b;
    }
    abort() {
      this.onabort?.();
    }
  }

  it('sends the same strong token on PATCH, HEAD and DELETE', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const transfer = resumableSender()(request('abc', { token: undefined, resume: true }), () => undefined);
    try {
      const head = FakeXhr.last;
      expect(head.method).toBe('HEAD');
      const token = head.headers['Upload-Token'];
      expect(token).toMatch(/^[A-Za-z0-9._-]{16,64}$/);
      head.status = 204;
      head.reply = { 'Upload-Offset': '1' };
      head.onload?.();

      await vi.waitFor(() => expect(FakeXhr.last.method).toBe('PATCH'));
      expect(FakeXhr.last.headers['Upload-Token']).toBe(token);
      transfer.abort();
      expect(FakeXhr.last.method).toBe('DELETE');
      expect(FakeXhr.last.headers['Upload-Token']).toBe(token);
      FakeXhr.last.onload?.();
    } finally {
      transfer.abort();
      await transfer.done;
      vi.unstubAllGlobals();
    }
  });

  it('builds the PATCH, HEAD and DELETE requests and reads Upload-Offset', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    try {
      setPrefixForTest('/files');
      const body = new Blob(['xyz']);
      const p = xhrWire.patch(
        { dir: '/a b/', name: 'c&d.txt', onConflict: 'rename', token: uploadToken, offset: 5, length: 8, body },
        () => undefined,
      );
      const x = FakeXhr.last;
      expect(x.method).toBe('PATCH');
      expect(x.url).toBe('/files/__serv/api/fs/upload?path=/a%20b/&name=c%26d.txt&onConflict=rename');
      expect(x.headers).toMatchObject({
        'X-Serv-Write': '1',
        Accept: 'application/json',
        'Upload-Offset': '5',
        'Upload-Length': '8',
        'Upload-Token': uploadToken,
      });
      expect(x.sent).toBe(body);
      x.status = 204;
      x.reply = { 'Upload-Offset': '8' };
      x.onload?.();
      expect(await p.done).toEqual({ status: 204, body: '', offset: 8 });

      const h = xhrWire.head({ dir: '/a/', name: 'f', token: uploadToken });
      expect(FakeXhr.last.method).toBe('HEAD');
      expect(FakeXhr.last.url).toBe('/files/__serv/api/fs/upload?path=/a/&name=f');
      expect(FakeXhr.last.headers['Upload-Token']).toBe(uploadToken);
      FakeXhr.last.onerror?.();
      expect(await h.done).toEqual({ status: 0, body: '', offset: null });

      const d = xhrWire.del({ dir: '/a/', name: 'f', token: uploadToken });
      expect(FakeXhr.last.method).toBe('DELETE');
      FakeXhr.last.onload?.();
      await d;
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
