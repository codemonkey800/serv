import { For, Show } from '@solidjs/web';
import { createMemo, createSignal, untrack } from 'solid-js';
import { create as createQr } from 'qrcode';
import { downloadUrl } from '../api/client';
import { currentInfo, info } from '../api/info';
import type { ArchiveFormat, Info } from '../api/types';
import { mode, path, rawUrl } from '../app/router';
import { showHidden } from '../browser/order';
import { useDismiss, type PopHandle } from '../lib/dismiss';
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

// ---- download choices, shared with the selection's actions ----

/** The archive formats a download menu offers. */
export const ARCHIVE_CHOICES: { id: ArchiveFormat; label: string; hint: string }[] = [
  { id: 'zip', label: 'Zip', hint: '.zip' },
  { id: 'tar', label: 'Tar', hint: '.tar' },
  { id: 'tar.gz', label: 'Gzipped tar', hint: '.tar.gz' },
];

/** The download commands a menu offers to copy. */
export const COMMAND_CHOICES: { id: CommandKind; label: string; hint: string }[] = [
  { id: 'curl-zip', label: 'curl', hint: '.zip' },
  { id: 'curl-tar', label: 'curl', hint: '.tar' },
  { id: 'curl-tar.gz', label: 'curl', hint: '.tar.gz' },
  { id: 'wget', label: 'wget', hint: 'recursive' },
];

/** Copies the command `build` makes from the server's info, and says whether it worked. */
export async function copyDownloadCommand(build: (info: Info | undefined) => string): Promise<void> {
  const loaded = currentInfo();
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
}

// ---- component ----

/** The header's folder download: a button opening a menu of archive formats. */
function FolderDownload() {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) trigger?.focus();
  };
  const copyCommand = (kind: CommandKind) => {
    close(true);
    return copyDownloadCommand((i) =>
      downloadCommand(kind, {
        origin: location.origin,
        path: path(),
        rootName: i?.rootName,
        auth: i?.auth ?? false,
        hidden: showHidden(),
      }),
    );
  };
  useDismiss(open, () => root, close);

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
          <For each={ARCHIVE_CHOICES}>
            {(f) => (
              <a
                class="mi"
                role="menuitem"
                href={downloadHref(path(), false, f.id)}
                download=""
                onClick={() => close(true)}
              >
                {f.label}
                <small>{f.hint}</small>
              </a>
            )}
          </For>
          <div class="msep" />
          <div role="group" aria-label="Copy command">
            <div class="mhead">Copy command</div>
            <For each={COMMAND_CHOICES}>
              {(c) => (
                <button
                  class="mi"
                  role="menuitem"
                  data-copy={c.id}
                  onClick={() => copyCommand(c.id)}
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

/** The QR code of a link, with the link it holds, or a note when no code can hold it. */
export function QrCode(props: { text: string }) {
  // A link of over about 2,300 bytes fits no QR code at this error correction level, and the
  // encoder throws.
  const qr = createMemo(() => {
    try {
      return qrPath(props.text);
    } catch {
      return null;
    }
  });
  return (
    <Show when={qr()} fallback={<small>This link is too long for a QR code.</small>}>
      {(code) => (
        <>
          <div class="qr">
            <svg
              viewBox={`-2 -2 ${code().size + 4} ${code().size + 4}`}
              width="132"
              height="132"
              role="img"
              aria-label="QR code for this link"
              shape-rendering="crispEdges"
            >
              <path d={code().d} fill="var(--c-qr-ink)" />
            </svg>
          </div>
          <code class="qr-url">{props.text}</code>
          <small>Scan to open on a phone on the same network.</small>
        </>
      )}
    </Show>
  );
}

/** The link to `href`, a Copy button and a QR code. The header's popover and an entry's dialog show it. */
export function ShareBody(props: { href: string; isFile: boolean }) {
  const qrText = () => shareableUrl(props.href, currentInfo()?.lanUrls ?? []);
  const copy = async () => {
    if (await copyText(props.href)) toast('Link copied');
    else toast('Could not copy the link', { kind: 'error' });
  };
  return (
    <>
      <h3>{props.isFile ? 'Share this file' : 'Share this folder'}</h3>
      <div class="lnk">
        <input readonly value={props.href} aria-label="Link" onFocus={(e) => e.currentTarget.select()} />
        <button type="button" class="btn pri" onClick={copy}>
          <Icon name="copy" />
          Copy
        </button>
      </div>
      <QrCode text={qrText()} />
    </>
  );
}

/** The Share button and its popover. `handle` lets a menu open the popover too. */
export function ShareButton(props: { handle?: (h: PopHandle) => void }) {
  const [open, setOpen] = createSignal(false);
  const [href, setHref] = createSignal('');
  let root: HTMLDivElement | undefined;
  let trigger: HTMLButtonElement | undefined;
  let opener: HTMLElement | undefined;

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) (opener ?? trigger)?.focus();
  };
  const toggle = (from?: HTMLElement) => {
    opener = from;
    if (!open()) setHref(location.href);
    setOpen(!open());
  };
  untrack(() => props.handle)?.({ toggle });

  useDismiss(open, () => root, close);

  return (
    <div class="pop" ref={root}>
      <button
        ref={trigger}
        class="ibtn"
        aria-haspopup="dialog"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label="Share"
        title="Share link and QR code"
        onClick={() => toggle()}
      >
        <Icon name="share" />
      </button>
      <Show when={open()}>
        <div class="menu share" role="dialog" aria-label="Share link">
          <ShareBody href={href()} isFile={mode() === 'view'} />
        </div>
      </Show>
    </div>
  );
}

/** The folder header's Share and Download buttons. */
export function ShareMenu() {
  return (
    <>
      <ShareButton />
      <FolderDownload />
    </>
  );
}
