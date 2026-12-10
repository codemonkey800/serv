import { For, Show } from '@solidjs/web';
import { createSignal, onCleanup } from 'solid-js';
import { create as createQr } from 'qrcode';
import { downloadUrl } from '../api/client';
import { currentInfo, info } from '../api/info';
import type { ArchiveFormat, Info } from '../api/types';
import { mode, path, rawUrl } from '../app/router';
import { showHidden } from '../browser/order';
import { Icon } from '../lib/icons';
import { toast } from '../lib/toast';
import { downloadCommand, type CommandKind } from './command';
import './share.css';

// ---- helpers (exported for tests) ----

/** True for localhost names and loopback addresses, which a phone can't reach. */
export function isLoopback(hostname: string): boolean {
  const h = hostname.toLowerCase().replace(/^\[|\]$/g, '');
  return (
    h === 'localhost' ||
    h.endsWith('.localhost') ||
    h === '::1' ||
    h === '0.0.0.0' ||
    /^127(\.\d{1,3}){3}$/.test(h)
  );
}

/**
 * The URL to encode in the QR code. On a loopback host the first LAN URL's origin replaces it,
 * keeping the path, query and hash. Otherwise the URL is unchanged.
 */
export function shareableUrl(href: string, lanUrls: readonly string[]): string {
  const u = new URL(href);
  if (!isLoopback(u.hostname) || !lanUrls.length) return u.href;
  let lan: URL;
  try {
    lan = new URL(lanUrls[0]);
  } catch {
    return u.href;
  }
  u.protocol = lan.protocol;
  u.host = lan.host;
  return u.href;
}

/** Copies text. Uses the async clipboard in secure contexts, else a hidden textarea. */
export async function copyText(text: string): Promise<boolean> {
  if (globalThis.isSecureContext && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Permission denied or no focus: try the legacy path below.
    }
  }
  return legacyCopy(text);
}

function legacyCopy(text: string): boolean {
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.setAttribute('readonly', '');
  ta.style.position = 'fixed';
  ta.style.top = '0';
  ta.style.left = '-9999px';
  ta.style.opacity = '0';
  document.body.appendChild(ta);
  const active = document.activeElement as HTMLElement | null;
  ta.focus();
  ta.select();
  ta.setSelectionRange(0, text.length);
  let ok = false;
  try {
    ok = typeof document.execCommand === 'function' && document.execCommand('copy');
  } catch {
    ok = false;
  }
  ta.remove();
  active?.focus?.();
  return ok;
}

/** SVG path data and size for a QR code, one 1×1 square per dark module. */
export function qrPath(text: string): { size: number; d: string } {
  const { modules } = createQr(text, { errorCorrectionLevel: 'M' });
  const n = modules.size;
  let d = '';
  for (let r = 0; r < n; r++) {
    for (let c = 0; c < n; c++) {
      if (modules.get(r, c)) d += `M${c} ${r}h1v1h-1z`;
    }
  }
  return { size: n, d };
}

/** Where a download link points: `?download` for a file, an archive (zip by default) for a folder. */
export function downloadHref(p: string, isFile: boolean, format?: ArchiveFormat): string {
  return isFile ? rawUrl(p) + '?download' : downloadUrl(p, format);
}

// ---- component ----

const FORMATS: { label: string; ext: string; format?: ArchiveFormat }[] = [
  { label: 'Zip', ext: '.zip' },
  { label: 'Tar', ext: '.tar', format: 'tar' },
  { label: 'Gzipped tar', ext: '.tar.gz', format: 'tar.gz' },
];

const COMMANDS: { kind: CommandKind; label: string; hint: string }[] = [
  { kind: 'curl-zip', label: 'curl', hint: '.zip' },
  { kind: 'curl-tar', label: 'curl', hint: '.tar' },
  { kind: 'curl-tar.gz', label: 'curl', hint: '.tar.gz' },
  { kind: 'wget', label: 'wget', hint: 'recursive' },
];

/** The header's folder download: a button opening a menu of archive formats. */
function FolderDownload() {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  const onDocPointer = (e: PointerEvent) => {
    if (open() && root && !root.contains(e.target as Node)) close();
  };
  const onDocKey = (e: KeyboardEvent) => {
    if (open() && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  };
  const copyCommand = async (kind: CommandKind) => {
    const build = (i: Info | undefined) =>
      downloadCommand(kind, {
        origin: location.origin,
        path: path(),
        rootName: i?.rootName,
        auth: i?.auth ?? false,
        hidden: showHidden(),
      });
    const loaded = currentInfo();
    close(true);
    let cmd: string;
    if (loaded) {
      // No await before the clipboard write, so it keeps the user gesture (Safari).
      cmd = build(loaded);
    } else {
      // Without info the command would miss the login prompt and the root's name.
      try {
        cmd = build(await info());
      } catch {
        toast('Could not copy the command', { kind: 'error' });
        return;
      }
    }
    if (await copyText(cmd)) toast('Command copied');
    else toast('Could not copy the command', { kind: 'error' });
  };
  document.addEventListener('pointerdown', onDocPointer);
  document.addEventListener('keydown', onDocKey, true);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDocPointer);
    document.removeEventListener('keydown', onDocKey, true);
  });

  return (
    <div class="pop" ref={root}>
      <button
        ref={trigger}
        class="ibtn lbl"
        aria-haspopup="menu"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label="Download folder"
        title="Download this folder"
        onClick={() => setOpen(!open())}
      >
        <Icon name="download" />
        <span class="hide-sm dl-lbl">Download folder</span>
      </button>
      <Show when={open()}>
        <div class="menu" role="menu" aria-label="Download folder">
          <div class="mhead">Download as</div>
          <For each={FORMATS}>
            {(f) => (
              <a
                class="mi"
                role="menuitem"
                href={downloadHref(path(), false, f.format)}
                download=""
                onClick={() => close(true)}
              >
                {f.label}
                <small>{f.ext}</small>
              </a>
            )}
          </For>
          <div class="msep" />
          <div role="group" aria-label="Copy command">
            <div class="mhead">Copy command</div>
            <For each={COMMANDS}>
              {(c) => (
                <button
                  class="mi"
                  role="menuitem"
                  data-copy={c.kind}
                  onClick={() => copyCommand(c.kind)}
                >
                  {c.label}
                  <small>{c.hint}</small>
                </button>
              )}
            </For>
          </div>
        </div>
      </Show>
    </div>
  );
}

function QrCode(props: { text: string }) {
  const qr = () => qrPath(props.text);
  const box = () => qr().size + 4;
  return (
    <div class="qr">
      <svg
        viewBox={`-2 -2 ${box()} ${box()}`}
        width="132"
        height="132"
        role="img"
        aria-label="QR code for this link"
        shape-rendering="crispEdges"
      >
        <path d={qr().d} fill="var(--c-qr-ink)" />
      </svg>
    </div>
  );
}

export function ShareMenu() {
  const [open, setOpen] = createSignal(false);
  const [href, setHref] = createSignal('');
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;

  const isFile = () => mode() === 'view';
  const qrText = () => shareableUrl(href(), currentInfo()?.lanUrls ?? []);

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  const toggle = () => {
    if (!open()) setHref(location.href);
    setOpen(!open());
  };

  const copy = async () => {
    const url = location.href;
    if (await copyText(url)) toast('Link copied');
    else toast('Could not copy the link', { kind: 'error' });
  };

  const onDocPointer = (e: PointerEvent) => {
    if (open() && root && !root.contains(e.target as Node)) close();
  };
  const onDocKey = (e: KeyboardEvent) => {
    if (open() && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  };
  document.addEventListener('pointerdown', onDocPointer);
  document.addEventListener('keydown', onDocKey, true);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDocPointer);
    document.removeEventListener('keydown', onDocKey, true);
  });

  return (
    <>
      <div class="pop" ref={root}>
        <button
          ref={trigger}
          class="ibtn"
          aria-haspopup="dialog"
          aria-expanded={open() ? 'true' : 'false'}
          aria-label="Share"
          title="Share link and QR code"
          onClick={toggle}
        >
          <Icon name="share" />
        </button>
        <Show when={open()}>
          <div class="menu share" role="dialog" aria-label="Share link">
            <h3>{isFile() ? 'Share this file' : 'Share this folder'}</h3>
            <div class="lnk">
              <input
                readonly
                value={href()}
                aria-label="Link"
                onFocus={(e) => e.currentTarget.select()}
              />
              <button class="btn pri" onClick={copy}>
                <Icon name="copy" />
                Copy
              </button>
            </div>
            <QrCode text={qrText()} />
            <code class="qr-url">{qrText()}</code>
            <small>Scan to open on a phone on the same network.</small>
          </div>
        </Show>
      </div>
      <Show when={isFile()} fallback={<FolderDownload />}>
        <a
          class="ibtn lbl"
          href={downloadHref(path(), true)}
          download=""
          aria-label="Download file"
          title="Download this file"
        >
          <Icon name="download" />
          <span class="hide-sm dl-lbl">Download</span>
        </a>
      </Show>
    </>
  );
}
