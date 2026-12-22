import { API_URL } from "./config";
import { clearTokens, getTokens, saveTokens } from "./storage";

export type Role = "viewer" | "agent" | "manager" | "admin" | "owner";

export interface TokenPair {
  access_token: string;
  refresh_token: string;
  token_type: string;
  expires_in: number;
  account_id: string;
  role: Role;
  is_super_admin: boolean;
}

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

let refreshPromise: Promise<string | null> | null = null;

async function tryRefreshToken(): Promise<string | null> {
  if (refreshPromise) return refreshPromise;
  refreshPromise = (async () => {
    try {
      const { refreshToken } = await getTokens();
      if (!refreshToken) return null;
      const res = await fetch(`${API_URL}/api/v1/auth/refresh`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ refresh_token: refreshToken, device_name: "mobile" }),
      });
      if (!res.ok) {
        await clearTokens();
        return null;
      }
      const data = (await res.json()) as TokenPair;
      await saveTokens(data.access_token, data.refresh_token);
      return data.access_token;
    } catch {
      return null;
    } finally {
      refreshPromise = null;
    }
  })();
  return refreshPromise;
}

export interface RequestOptions {
  method?: "GET" | "POST" | "PATCH" | "DELETE";
  body?: unknown;
  auth?: boolean;
}

export async function apiRequest<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const { method = "GET", body, auth = true } = opts;
  const doFetch = async (token: string | null) => {
    const headers: Record<string, string> = { "Content-Type": "application/json" };
    if (auth && token) headers.Authorization = `Bearer ${token}`;
    return fetch(`${API_URL}${path}`, {
      method,
      headers,
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
  };

  let token: string | null = null;
  if (auth) {
    token = (await getTokens()).accessToken;
  }

  let res = await doFetch(token);
  if (res.status === 401 && auth) {
    const fresh = await tryRefreshToken();
    if (fresh) {
      res = await doFetch(fresh);
    }
  }

  if (!res.ok) {
    let code = "request_failed";
    let message = `Request failed (${res.status})`;
    try {
      const errJson = (await res.json()) as { error?: { code?: string; message?: string } };
      if (errJson.error?.code) code = errJson.error.code;
      if (errJson.error?.message) message = errJson.error.message;
    } catch {
      // Keep default message
    }
    throw new ApiError(res.status, code, message);
  }

  if (res.status === 204) return undefined as T;
  return (await res.json()) as T;
}
