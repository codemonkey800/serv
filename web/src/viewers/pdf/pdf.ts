// The pdf.js boundary: worker setup, opening a document with a password prompt, outline targets.
import { getDocument, GlobalWorkerOptions, PasswordResponses, type PDFDocumentProxy } from 'pdfjs-dist';
// A same-origin URL for the worker, which the CSP's worker-src 'self' allows.
import workerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';

GlobalWorkerOptions.workerSrc = workerUrl;

export type { PDFDocumentProxy };

/** Asked for a password: `wrong` after a rejected one. Resolving null gives up. */
export type PasswordPrompt = (wrong: boolean) => Promise<string | null>;

export interface Opened {
  promise: Promise<PDFDocumentProxy>;
  destroy: () => void;
}

/** Opens `src` with pdf.js. Range requests and streaming come from the server's Accept-Ranges. */
export function openPdf(src: string, askPassword: PasswordPrompt): Opened {
  const task = getDocument({
    url: new URL(src, location.href).href,
    enableXfa: false,
  });
  task.onPassword = (update: (pw: string) => void, reason: number) => {
    void askPassword(reason === PasswordResponses.INCORRECT_PASSWORD).then((pw) => {
      if (pw == null) void task.destroy();
      else update(pw);
    });
  };
  return { promise: task.promise, destroy: () => void task.destroy() };
}

/** A readable reason for a load failure. */
export function failureReason(e: unknown): string {
  const name = (e as { name?: string } | null)?.name;
  if (name === 'InvalidPDFException') return "The file isn't a valid PDF.";
  if (name === 'ResponseException' || name === 'MissingPDFException') {
    const status = (e as { status?: number }).status;
    return status ? `The server answered ${status}.` : "The file couldn't be fetched.";
  }
  const msg = e instanceof Error ? e.message : String(e ?? '');
  return msg ? `${msg.replace(/\.$/, '')}.` : 'pdf.js could not read it.';
}

export interface Target {
  page: number;
  /** The y coordinate in PDF points (measured from the page bottom), when the destination names one. */
  top: number | null;
}

/** Resolves an outline destination to a 0-based page and an optional top offset in points. */
export async function resolveDest(doc: PDFDocumentProxy, dest: string | unknown[] | null): Promise<Target | null> {
  const explicit = typeof dest === 'string' ? await doc.getDestination(dest) : dest;
  if (!Array.isArray(explicit) || !explicit.length) return null;
  const ref = explicit[0];
  let page: number;
  if (typeof ref === 'number') page = ref;
  else if (ref && typeof ref === 'object') page = await doc.getPageIndex(ref as { num: number; gen: number });
  else return null;
  // [ref, {name: 'XYZ'}, left, top, zoom] or [ref, {name: 'FitH' | 'FitBH'}, top].
  const kind = (explicit[1] as { name?: string } | undefined)?.name;
  const raw = kind === 'XYZ' ? explicit[3] : kind === 'FitH' || kind === 'FitBH' ? explicit[2] : null;
  return { page, top: typeof raw === 'number' ? raw : null };
}
