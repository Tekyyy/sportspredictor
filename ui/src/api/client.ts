const TOKEN_KEY = "gridiron.token";

export function loadToken(): string | null {
  try {
    return localStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

export function saveToken(token: string | null) {
  try {
    if (token) localStorage.setItem(TOKEN_KEY, token);
    else localStorage.removeItem(TOKEN_KEY);
  } catch {
    /* storage can be unavailable (private mode); the session still works in memory */
  }
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

/** True only when the server rejected the session itself; a dropped connection or a server error is not a sign-out. */
export function sessionGone(e: unknown): boolean {
  return e instanceof ApiError && e.status === 401;
}

let currentToken: string | null = loadToken();
export function setClientToken(t: string | null) {
  currentToken = t;
}

/** The last answer to a few GET paths in this tab, so a panel opened again shows at once
 * while a fresh copy loads behind it. */
const kept = new Map<string, unknown>();
const KEEP = 40;

export function keptGet<T>(path: string): T | undefined {
  return kept.get(path) as T | undefined;
}

export async function apiKept<T>(path: string): Promise<T> {
  const d = await api<T>(path);
  kept.delete(path);
  kept.set(path, d);
  if (kept.size > KEEP) kept.delete(kept.keys().next().value as string);
  return d;
}

export async function api<T>(path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (currentToken) headers.Authorization = `Bearer ${currentToken}`;
  if (body !== undefined) headers["Content-Type"] = "application/json";
  let res: Response;
  try {
    res = await fetch(path, {
      method: body === undefined ? "GET" : "POST",
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, "Can't reach the exchange. Check that the server is running, then try again.");
  }
  const text = await res.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    /* non-JSON body */
  }
  if (!res.ok) {
    const msg = (data as { error?: string } | null)?.error ?? `Request failed (${res.status})`;
    throw new ApiError(res.status, msg);
  }
  return data as T;
}
