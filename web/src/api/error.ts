import type { ApiErrorCode } from './types';

const KNOWN: ReadonlySet<string> = new Set([
  'bad_request',
  'unauthorized',
  'forbidden',
  'not_found',
  'conflict',
  'too_large',
  'unsupported',
  'write_disabled',
  'not_implemented',
]);

const BY_STATUS: Record<number, ApiErrorCode> = {
  400: 'bad_request',
  401: 'unauthorized',
  403: 'forbidden',
  404: 'not_found',
  405: 'bad_request',
  409: 'conflict',
  413: 'too_large',
  415: 'unsupported',
  501: 'not_implemented',
};

export class ApiError extends Error {
  readonly code: ApiErrorCode;
  /** HTTP status, or 0 when there was no response. */
  readonly status: number;

  constructor(code: ApiErrorCode, message: string, status: number) {
    super(message);
    this.name = 'ApiError';
    this.code = code;
    this.status = status;
  }
}

export function isApiError(e: unknown): e is ApiError {
  return e instanceof ApiError;
}

export function isAbort(e: unknown): boolean {
  return e instanceof DOMException && e.name === 'AbortError';
}

/** Turns a non-2xx response into an ApiError, using the docs/api.md error body when present. */
export async function errorFromResponse(res: Response): Promise<ApiError> {
  let code: ApiErrorCode | undefined;
  let message: string | undefined;
  try {
    const body = (await res.json()) as { error?: unknown; message?: unknown };
    if (typeof body.error === 'string' && KNOWN.has(body.error)) code = body.error as ApiErrorCode;
    if (typeof body.message === 'string') message = body.message;
  } catch {
    // not JSON
  }
  code ??= BY_STATUS[res.status] ?? 'unknown';
  return new ApiError(code, message ?? (res.statusText || `HTTP ${res.status}`), res.status);
}
