// The shared text editor used by the code, text and Markdown viewers: it loads a file fresh with its
// ETag, edits it in a <textarea> and saves through PUT /__serv/api/fs/edit with If-Match, so a change
// made elsewhere is a 412 and never a silent overwrite. Line endings and a BOM survive a save (D23).
import { Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, onSettled, untrack } from 'solid-js';
import { resolvedTheme } from '../../app/theme';
import { editFile, readForEdit } from '../../api/client';
import { isAbort, isApiError } from '../../api/error';
import type { Entry } from '../../api/types';
import { formatSize } from '../../lib/format';
import { lineTokenizer } from '../../lib/highlight';
import { Icon } from '../../lib/icons';
import { useShortcut } from '../../lib/keys';
import { toast } from '../../lib/toast';
import { Scrim } from '../../write/Dialogs';
import { PLAIN_BYTES, PLAIN_LINES } from '../code/lines';
import Backdrop, { type BackdropApi } from './backdrop';
import { placeCaret } from './place';
import { gutterWidth, scrollbarWidth } from './sync';
import { createRehighlighter } from './tokens';
import { byteLength, decode, encode, lineAt, lineStart, toLf, type Eol } from './text';
import './edit.css';

export interface EditorProps {
  entry: Entry;
  /** The folder the file is in, as the `path` the edit route takes. */
  dir: string;
  /** The size cap in bytes (`info.maxEdit`). */
  maxBytes: number;
  /** Soft wrap: on for Markdown and plain text, off for code. */
  wrap: boolean;
  /** The 1-based line to open at: the caret goes to its start and it scrolls to the top. Read once. Default 1. */
  line?: number;
  /** The grammar to highlight with while editing. Absent or null is the plain editor. */
  lang?: string | null;
  /** The viewer's highlighted lines for `text`, shown until the editor's own tokenizing catches up. Read once. */
  seed?: { text: string; lines: string[] } | null;
  /** Called after each successful save with the new entry and the text now on disk (without a BOM). */
  onSaved: (entry: Entry, text: string) => void;
  /** Leave edit mode. */
  onExit: () => void;
  /** Reports whether there are unsaved changes. */
  onDirty: (dirty: boolean) => void;
}

type Phase = { kind: 'loading' } | { kind: 'ready' } | { kind: 'away'; why: string };

function messageOf(e: unknown): string {
  if (isApiError(e)) return e.message;
  return e instanceof Error ? e.message : String(e);
}

export default function Editor(props: EditorProps) {
  const [phase, setPhase] = createSignal<Phase>({ kind: 'loading' }, { ownedWrite: true });
  const [text, setText] = createSignal('', { ownedWrite: true });
  // What is on disk, in the editor's LF form: `text() !== base()` is the dirty flag.
  const [base, setBase] = createSignal('', { ownedWrite: true });
  const [eol, setEol] = createSignal<Eol>('lf', { ownedWrite: true });
  const [bom, setBom] = createSignal(false, { ownedWrite: true });
  const [etag, setEtag] = createSignal<string | null>(null, { ownedWrite: true });
  const [saving, setSaving] = createSignal(false, { ownedWrite: true });
  const [conflict, setConflict] = createSignal(false, { ownedWrite: true });
  const [failure, setFailure] = createSignal<string | null>(null, { ownedWrite: true });
  const [confirming, setConfirming] = createSignal(false, { ownedWrite: true });
  let field: HTMLTextAreaElement | undefined;
  let ctrl: AbortController | undefined;
  // The line the field opens at. Reload moves it to the line the caret was on.
  let openAt = untrack(() => props.line) ?? 1;
  // Signal writes are batched, so a second save in the same tick would still read `saving()` as false.
  let inFlight = false;

  const dirty = () => phase().kind === 'ready' && text() !== base();
  // The UTF-8 size of what would be written. Skipped while the text is far under the cap.
  const size = createMemo(() => {
    const t = text();
    if (t.length * 3 + 3 <= props.maxBytes) return t.length;
    return byteLength(encode(t, eol(), bom()));
  });
  const tooLarge = () => size() > props.maxBytes;

  const lines = createMemo(() => text().split('\n'));
  // The highlighted layer follows the viewer's limits: it counts lines without the empty one after a final newline
  // (the viewer's `splitLines` drops it) and bytes as UTF-8.
  const withinLimits = createMemo(
    () => lines().length - (text().endsWith('\n') ? 1 : 0) <= PLAIN_LINES && size() <= PLAIN_BYTES,
  );
  // Whether the text can be highlighted at all. Not tied to the phase, so a Reload keeps the tokenizer.
  const highlighted = createMemo(() => !!props.lang && withinLimits());
  // The highlighted layer is on while the field is up and the text can be highlighted.
  const over = createMemo(() => phase().kind === 'ready' && highlighted());
  const [html, setHtml] = createSignal<string[]>([], { ownedWrite: true });
  let backdrop: BackdropApi | undefined;
  let pane: HTMLElement | undefined;
  /** Puts the layer where the field is. `measure` also re-reads the scrollbar width, which makes the layer's text column. */
  const sync = (measure = false) => {
    if (!field || !backdrop || !over()) return;
    backdrop.sync(field, measure);
    if (measure) pane?.style.setProperty('--sbw', `${scrollbarWidth(field)}px`);
  };
  // Typing and recolouring do not move the layer, so they ask for one sync per frame instead of a forced layout each.
  const frame: (fn: () => void) => number =
    typeof requestAnimationFrame === 'function' ? requestAnimationFrame : (fn) => window.setTimeout(fn, 16);
  const unframe: (id: number) => void = typeof cancelAnimationFrame === 'function' ? cancelAnimationFrame : clearTimeout;
  let queued = 0;
  let queuedMeasure = false;
  const syncSoon = (measure = false) => {
    queuedMeasure ||= measure;
    if (queued) return;
    queued = frame(() => {
      queued = 0;
      const m = queuedMeasure;
      queuedMeasure = false;
      sync(m);
    });
  };
  let ro: ResizeObserver | undefined;
  onCleanup(() => {
    ro?.disconnect();
    if (queued) unframe(queued);
  });
  const rehl = createRehighlighter({ onChange: (h) => setHtml(h) });
  onCleanup(() => rehl.dispose());
  let seed = untrack(() => props.seed) ?? null;

  createEffect(
    () => (over() ? lines() : null),
    (ls) => {
      if (!ls) return;
      let lineSeed: string[] | undefined;
      if (seed) {
        if (toLf(seed.text) === untrack(text)) {
          // The viewer drops a final empty line; the field has it.
          lineSeed = untrack(text).endsWith('\n') ? [...seed.lines, ''] : seed.lines;
        }
        seed = null;
      }
      rehl.setLines(ls, lineSeed);
    },
  );

  createEffect(
    () => ({ lang: highlighted() ? (props.lang ?? null) : null, theme: resolvedTheme() }),
    ({ lang, theme }) => {
      if (!lang) {
        rehl.setTokenizer(null);
        return;
      }
      let stale = false;
      lineTokenizer(lang, theme).then(
        (t) => {
          if (!stale) rehl.setTokenizer(t);
        },
        () => {},
      );
      return () => {
        stale = true;
      };
    },
  );

  // A new line count changes the layer's height and may add or remove the field's scrollbar. Colouring does not.
  createEffect(() => html().length, () => syncSoon(true));

  const away = (why: string) => setPhase({ kind: 'away', why });

  const load = async () => {
    if (field?.isConnected) openAt = lineAt(field.value, field.selectionStart);
    ctrl?.abort();
    const mine = new AbortController();
    ctrl = mine;
    setPhase({ kind: 'loading' });
    try {
      const r = await readForEdit(props.entry.path, props.maxBytes, mine.signal);
      if (mine.signal.aborted) return;
      if (r.tooBig) return away(`This file is over ${formatSize(props.maxBytes)}, so it is read-only here.`);
      const d = decode(r.bytes);
      if (!d.ok) {
        return away(
          d.reason === 'nul'
            ? 'This file holds binary data (a NUL byte), so it is read-only here.'
            : "This file isn't valid UTF-8 text, so it is read-only here.",
        );
      }
      if (!r.etag) return away("The server sent no ETag for this file, so a save couldn't be checked against other changes. It is read-only here.");
      setText(d.text);
      setBase(d.text);
      setEol(d.eol);
      setBom(d.bom);
      setEtag(r.etag);
      setConflict(false);
      setFailure(null);
      setPhase({ kind: 'ready' });
    } catch (e) {
      if (isAbort(e) || mine.signal.aborted) return;
      away(`Couldn't load ${props.entry.name}: ${messageOf(e)}`);
    }
  };

  onSettled(() => {
    void load();
  });

  createEffect(dirty, (d) => props.onDirty(d));

  const beforeUnload = (e: BeforeUnloadEvent) => {
    if (!dirty()) return;
    e.preventDefault();
    e.returnValue = '';
  };
  window.addEventListener('beforeunload', beforeUnload);
  onCleanup(() => {
    window.removeEventListener('beforeunload', beforeUnload);
    ctrl?.abort();
    props.onDirty(false);
  });

  /** `force` saves without If-Match: the "Overwrite" choice after a 412. */
  const save = async (force = false) => {
    if (inFlight || phase().kind !== 'ready' || tooLarge() || (!force && !dirty())) return;
    inFlight = true;
    setSaving(true);
    setFailure(null);
    const saved = text();
    try {
      const out = encode(saved, eol(), bom());
      const r = await editFile(
        props.dir,
        props.entry.name,
        out,
        { onConflict: 'overwrite', ifMatch: force ? undefined : (etag() ?? undefined) },
      );
      setEtag(r.etag);
      setBase(saved);
      // Mixed endings were saved as LF.
      if (eol() === 'mixed') setEol('lf');
      setConflict(false);
      toast('Saved');
      props.onSaved(r.entry, encode(saved, eol(), false));
      // Refreshes the browser's cache entry so reopening the file shows the saved text. Best effort.
      void readForEdit(props.entry.path, props.maxBytes).catch(() => {});
    } catch (e) {
      if (isApiError(e) && e.status === 412) {
        setConflict(true);
      } else {
        const msg = messageOf(e);
        setFailure(msg);
        toast(msg, { kind: 'error' });
      }
    } finally {
      inFlight = false;
      setSaving(false);
    }
  };

  const done = () => {
    if (dirty()) setConfirming(true);
    else props.onExit();
  };

  const insertTab = (el: HTMLTextAreaElement) => {
    // execCommand keeps the browser's undo history; setRangeText is the fallback.
    if (typeof document.execCommand === 'function' && document.execCommand('insertText', false, '\t')) return;
    el.setRangeText('\t', el.selectionStart, el.selectionEnd, 'end');
    setText(toLf(el.value));
  };

  // On the window, so Ctrl+S still saves after Esc has blurred the field or a click landed outside
  // it, instead of opening the browser's Save Page dialog.
  useShortcut('mod+s', () => void save(), { scope: 'viewer', inInput: true });
  const onFieldKeyDown = (e: KeyboardEvent) => {
    const el = e.currentTarget as HTMLTextAreaElement;
    if (e.key === 'Tab' && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey && !e.isComposing) {
      e.preventDefault();
      insertTab(el);
    } else if (e.key === 'Escape') {
      e.stopPropagation();
      el.blur();
    }
  };

  return (
    <div class="edt" data-editor>
      <div class="dtool">
        <span class="meta">Editing {props.entry.name}</span>
        <Show when={dirty()}>
          <span class="meta" data-unsaved>
            · unsaved changes
          </span>
        </Show>
        <span class="sp" />
        <Show when={phase().kind === 'ready'}>
          <button
            class="btn pri"
            data-action="save"
            disabled={!dirty() || saving() || tooLarge()}
            title="Save (Ctrl+S)"
            onClick={() => void save()}
          >
            {saving() ? 'Saving…' : 'Save'}
          </button>
        </Show>
        <button class="btn" data-action="done" onClick={done}>
          Done
        </button>
      </div>
      <Show when={conflict()}>
        <div class="note err" role="alert" data-conflict>
          <Icon name="alert" />
          <span>This file changed elsewhere since you opened it.</span>
          <span class="sp" />
          <button class="btn" data-action="reload" disabled={saving()} onClick={() => void load()}>
            Reload
          </button>
          <button class="btn" data-action="overwrite" disabled={saving()} onClick={() => void save(true)}>
            Overwrite
          </button>
          <button class="btn" data-action="keep" onClick={() => setConflict(false)}>
            Keep editing
          </button>
        </div>
      </Show>
      <Show when={failure()}>
        {(m) => (
          <div class="note err" role="alert" data-failure>
            <Icon name="alert" />
            <span>{m()}</span>
          </div>
        )}
      </Show>
      <Show when={phase().kind === 'ready' && eol() === 'mixed'}>
        <div class="note warn" data-mixed>
          <Icon name="alert" />
          <span>This file mixes line endings. Saving makes them all LF.</span>
        </div>
      </Show>
      <Show when={phase().kind === 'ready' && tooLarge()}>
        <div class="note err" role="status" data-toolarge>
          <Icon name="alert" />
          <span>
            This text is {formatSize(size())}, over the {formatSize(props.maxBytes)} limit, so it can't be saved. Remove some to save.
          </span>
        </div>
      </Show>
      <Show when={phase()} keyed>
        {(p) => (
          <>
            <Show when={p.kind === 'loading'}>
              <div class="away" role="status" data-loading>
                Loading {props.entry.name}…
              </div>
            </Show>
            <Show when={p.kind === 'away' ? p.why : null}>
              {(why) => (
                <div class="away" role="status" data-readonly>
                  <p>{why()}</p>
                  <button class="btn" data-action="back" onClick={() => props.onExit()}>
                    Back
                  </button>
                </div>
              )}
            </Show>
            <Show when={p.kind === 'ready'}>
              <div
                ref={(el: HTMLDivElement) => {
                  pane = el;
                }}
                class={{ pane: true, over: over(), wrap: props.wrap }}
                style={over() ? { '--gw': gutterWidth(lines().length) } : undefined}
              >
                <Show when={over()}>
                  <Backdrop
                    html={html()}
                    text={lines()}
                    wrap={props.wrap}
                    ref={(api) => {
                      backdrop = api;
                      queueMicrotask(() => sync(true));
                    }}
                  />
                </Show>
                <textarea
                  ref={(el: HTMLTextAreaElement) => {
                    field = el;
                    queueMicrotask(() => {
                      placeCaret(el, lineStart(el.value, openAt));
                      sync(true);
                    });
                    // One observer at a time: a Reload makes a new field, and the old one's observer must not linger.
                    ro?.disconnect();
                    if (typeof ResizeObserver !== 'undefined') {
                      ro = new ResizeObserver(() => syncSoon(true));
                      ro.observe(el);
                    }
                  }}
                  class={'field' + (tooLarge() ? ' err' : '')}
                  value={text()}
                  aria-label={`Edit ${props.entry.name}`}
                  wrap={props.wrap ? 'soft' : 'off'}
                  spellcheck={false}
                  autocomplete="off"
                  autocapitalize="off"
                  onInput={(e: InputEvent) => {
                    setText(toLf((e.currentTarget as HTMLTextAreaElement).value));
                    syncSoon();
                  }}
                  onScroll={() => sync()}
                  onKeyDown={onFieldKeyDown}
                />
              </div>
            </Show>
          </>
        )}
      </Show>
      <Show when={confirming()}>
        <Scrim onClose={() => setConfirming(false)}>
          <div class="dlg" role="dialog" aria-modal="true" aria-label="Discard changes?">
            <h2>Discard changes?</h2>
            <p>Your changes to {props.entry.name} haven't been saved.</p>
            <div class="acts">
              <button
                class="btn"
                data-action="keep-editing"
                onClick={() => {
                  setConfirming(false);
                  field?.focus();
                }}
              >
                Keep editing
              </button>
              <button
                class="btn dng"
                data-action="discard"
                onClick={() => {
                  setConfirming(false);
                  props.onExit();
                }}
              >
                Discard
              </button>
            </div>
          </div>
        </Scrim>
      </Show>
    </div>
  );
}
