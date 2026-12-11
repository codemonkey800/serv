import { For, Show } from '@solidjs/web';
import { createEffect, createSignal } from 'solid-js';
import { UI_HEADERS } from '../../api/client';
import Fallback from '../fallback';
import type { ViewerProps } from '../types';
import { baseName, fontFormat, readFontInfo, type FontInfo } from './info';
import './font.css';

export const SAMPLE_KEY = 'serv:fontSample';
export const DEFAULT_SAMPLE = 'The quick brown fox jumps over the lazy dog';
export const RAMP = [12, 16, 24, 32, 48, 72, 96] as const;
export const SIZE_MIN = 12;
export const SIZE_MAX = 160;
export const SIZE_DEFAULT = 72;
export const GLYPHS = [
  ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ',
  ...'abcdefghijklmnopqrstuvwxyz',
  ...'0123456789',
  ...'.,:;!?\'"()[]{}-–—_/\\&@#$%*+=<>',
];

export function loadSample(): string {
  try {
    const s = localStorage.getItem(SAMPLE_KEY);
    return s && s.trim() ? s : DEFAULT_SAMPLE;
  } catch {
    return DEFAULT_SAMPLE;
  }
}

export function saveSample(s: string) {
  try {
    if (s.trim()) localStorage.setItem(SAMPLE_KEY, s);
    else localStorage.removeItem(SAMPLE_KEY);
  } catch {
    // storage blocked: the sample lasts for this page only
  }
}

/** A family name no page font uses, so faces from different files never mix. */
let seq = 0;
const uniqueFamily = () => `serv-font-${++seq}`;

/** CSS `url("…")` for a URL, with quotes and backslashes escaped. */
const cssUrl = (src: string) => `url("${src.replace(/["\\\n]/g, (c) => (c === '\n' ? '' : `\\${c}`))}")`;

type Load =
  | { src: string; st: 'loading' | 'ready'; family: string }
  | { src: string; st: 'error'; reason: string; detail: string };

/**
 * Font viewer for TTF, OTF, WOFF and WOFF2. The file loads as a FontFace under a unique family,
 * added to `document.fonts` and removed again when the file changes or the viewer closes. Shows
 * an editable sample at a chosen size, a fixed size ramp, and a glyph grid.
 */
export default function FontViewer(props: ViewerProps) {
  const [load, setLoad] = createSignal<Load | null>(null);
  const [info, setInfo] = createSignal<{ src: string; info: FontInfo } | null>(null);
  const [sample, setSample] = createSignal(loadSample());
  const [size, setSize] = createSignal(SIZE_DEFAULT);

  createEffect(
    () => props.src,
    (src) => {
      let live = true;
      const fonts = typeof document !== 'undefined' ? document.fonts : undefined;
      if (typeof FontFace !== 'function' || !fonts) {
        setLoad({ src, st: 'error', reason: "This font can't be previewed", detail: "This browser can't load font files." });
        return;
      }
      const family = uniqueFamily();
      let face: FontFace;
      try {
        face = new FontFace(family, cssUrl(src));
      } catch (e) {
        setLoad({ src, st: 'error', reason: "This font couldn't be loaded", detail: reasonOf(e) });
        return;
      }
      fonts.add(face);
      setLoad({ src, st: 'loading', family });
      const ac = new AbortController();
      // The same bytes, read for the name table. Its status also explains a failed load, since
      // browsers report a bad download and an undecodable file alike as a network error.
      const status = fetch(src, { signal: ac.signal, headers: UI_HEADERS }).then(
        (r) => {
          if (r.ok)
            void r
              .arrayBuffer()
              .then(readFontInfo)
              .then(
                (i) => {
                  if (live) setInfo({ src, info: i });
                },
                () => {
                  // no metadata: the file name and extension stand in
                },
              );
          return r.status;
        },
        () => 0,
      );

      face.load().then(
        () => {
          if (live) setLoad({ src, st: 'ready', family });
        },
        async (e: unknown) => {
          const code = await status;
          if (live) setLoad({ src, st: 'error', reason: "This font couldn't be loaded", detail: failureDetail(code, e) });
        },
      );

      return () => {
        live = false;
        ac.abort();
        fonts.delete(face);
      };
    },
  );

  const cur = () => {
    const l = load();
    return l && l.src === props.src ? l : null;
  };
  const failed = () => {
    const l = cur();
    return l?.st === 'error' ? l : null;
  };
  const facts = () => {
    const i = info();
    return i && i.src === props.src ? i.info : {};
  };
  const family = () => facts().family || baseName(props.entry.name);
  const meta = () => {
    const f = facts();
    const parts = [family()];
    if (f.style) parts.push(f.style);
    if (f.glyphs) parts.push(`${f.glyphs.toLocaleString('en-US')} glyphs`);
    parts.push(fontFormat(props.entry.name));
    return parts.join(' · ');
  };
  const fontStyle = () => {
    const l = cur();
    return l && l.st !== 'error' ? { 'font-family': `"${l.family}", var(--font-ui)` } : undefined;
  };
  const shown = () => sample() || DEFAULT_SAMPLE;

  const onSample = (e: InputEvent & { currentTarget: HTMLDivElement }) => {
    const s = (e.currentTarget.textContent ?? '').replace(/\n/g, ' ');
    setSample(s);
    saveSample(s);
  };

  return (
    <Show
      when={!failed()}
      fallback={<Fallback {...props} reason={failed()?.reason} detail={failed()?.detail} />}
    >
      <div class="fontv" data-viewer="font" data-state={cur()?.st ?? 'loading'}>
        <div class="dtool">
          <label class="meta" for="fontv-size">
            Size
          </label>
          <input
            id="fontv-size"
            type="range"
            min={SIZE_MIN}
            max={SIZE_MAX}
            value={size()}
            aria-label="Preview size"
            onInput={(e) => setSize(Number(e.currentTarget.value))}
          />
          <span class="meta num" data-size-label>
            {size()} px
          </span>
          <span class="sp" />
          <span class="meta" data-font-meta title={meta()}>
            {meta()}
          </span>
        </div>
        <div class="font" style={fontStyle()}>
          <div
            class="fsamp"
            contenteditable="plaintext-only"
            spellcheck="false"
            role="textbox"
            aria-label="Sample text, editable"
            style={{ 'font-size': `${size()}px` }}
            ref={(el) => {
              el.textContent = sample();
            }}
            onInput={onSample}
            onKeyDown={(e) => {
              if (e.key === 'Enter') e.preventDefault();
            }}
          />
          <div class="framp" aria-label="Size ramp">
            <For each={RAMP}>
              {(px) => (
                <div class="frow" data-ramp={px}>
                  <span class="meta num">{px}</span>
                  <span class="ftxt" style={{ 'font-size': `${px}px` }}>
                    {shown()}
                  </span>
                </div>
              )}
            </For>
          </div>
          <div class="gl" aria-label="Glyphs">
            <For each={GLYPHS}>{(g) => <span>{g}</span>}</For>
          </div>
        </div>
      </div>
    </Show>
  );
}

function reasonOf(e: unknown): string {
  const raw =
    typeof e === 'string' ? e : e && typeof e === 'object' && 'message' in e ? (e as { message: unknown }).message : '';
  const msg = typeof raw === 'string' ? raw.trim() : '';
  return msg
    ? `The browser rejected the file: ${msg}`
    : 'The browser rejected the file. It may be damaged or not a font.';
}

/** Why a load failed: the HTTP status when the download failed, else the file itself. */
export function failureDetail(status: number, e: unknown): string {
  if (status >= 400) return `The download failed with HTTP ${status}.`;
  if (status === 0) return `The file couldn't be downloaded. ${reasonOf(e)}`;
  return "The browser couldn't decode it. The file may be damaged or not a font.";
}
