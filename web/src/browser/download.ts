// Starts a download without leaving the page: a link for a `GET`, or for a selection too long for
// a URL, a form posted into a hidden frame.
import type { DownloadRequest } from '../api/client';
import { toast } from '../lib/toast';

const FRAME = 'serv-download';

/** The message of serv's `{error, message}` answer, or null for anything else. */
function errorMessage(text: string): string | null {
  try {
    const body = JSON.parse(text) as { message?: unknown } | null;
    return typeof body?.message === 'string' && body.message ? body.message : null;
  } catch {
    return null;
  }
}

// An archive is an attachment, which never loads in the frame: whatever does load is a failure.
function report(frame: HTMLIFrameElement) {
  let text = '';
  try {
    const doc = frame.contentDocument;
    if (doc?.URL === 'about:blank') return; // the frame's own first load
    text = doc?.body?.textContent ?? '';
  } catch {
    // An error page from another origin, such as a proxy's: there is nothing to read.
  }
  toast(errorMessage(text) ?? "Couldn't start the download", { kind: 'error' });
}

/** The frame the form answers into, so an error never replaces the page. Kept once made. */
function ensureFrame() {
  if (document.querySelector(`iframe[name="${FRAME}"]`)) return;
  const frame = document.createElement('iframe');
  frame.name = FRAME;
  frame.hidden = true;
  frame.addEventListener('load', () => report(frame));
  document.body.appendChild(frame);
}

/** `name` is what to call a `GET`'s file when the server sends no `Content-Disposition`. */
export function startDownload(req: DownloadRequest, name = '') {
  if (req.method === 'GET') {
    const a = document.createElement('a');
    a.href = req.url;
    a.download = name;
    document.body.appendChild(a);
    a.click();
    a.remove();
    return;
  }
  ensureFrame();
  const form = document.createElement('form');
  form.method = 'post';
  form.action = req.action;
  form.target = FRAME;
  form.hidden = true;
  for (const [name, value] of req.fields) {
    const input = document.createElement('input');
    input.type = 'hidden';
    input.name = name;
    input.value = value;
    form.appendChild(input);
  }
  document.body.appendChild(form);
  form.submit();
  form.remove();
}
