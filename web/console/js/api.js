// Client for the customer endpoints that the web door allowlists
// (see compose/edge-proxy/default.conf, map $web_api_allowed).
//
// Session model (new-api): signing in sets an HttpOnly refresh cookie scoped to
// /api/user/auth and returns a short-lived access token. The access token lives in
// memory only; after a reload it is re-issued from the cookie. Nothing secret is ever
// written to localStorage.

export class ApiError extends Error {
  constructor(message, { status = 0, code = "" } = {}) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

const state = { token: "", expiresAt: 0, user: null, status: null };
let refreshing = null;
let onSessionLost = () => {};

export function setSessionLostHandler(fn) { onSessionLost = fn; }
export function currentUser() { return state.user; }
export function siteStatus() { return state.status || {}; }
export function accessToken() { return state.token; }

function adopt(data) {
  if (!data || !data.access_token) return false;
  state.token = data.access_token;
  state.expiresAt = Number(data.access_expires_at) || 0;
  if (data.user) state.user = data.user;
  return true;
}

function clearSession() {
  state.token = "";
  state.expiresAt = 0;
  state.user = null;
}

async function parse(res) {
  const text = await res.text();
  try { return text ? JSON.parse(text) : {}; } catch { return { success: false, message: text.slice(0, 200) }; }
}

function failure(res, body) {
  const message = body?.message || body?.error?.message
    || (res.status === 429 ? "Too many requests. Wait a moment and try again."
      : res.status >= 500 ? "The service is not responding. Try again in a few seconds."
        : `Request failed (${res.status}).`);
  return new ApiError(message, { status: res.status, code: body?.code || "" });
}

// Re-issue the access token from the refresh cookie. Resolves to true when signed in.
export function refresh() {
  if (!refreshing) {
    refreshing = (async () => {
      try {
        const res = await fetch("/api/user/auth/refresh", {
          method: "POST", credentials: "same-origin", headers: { Accept: "application/json" },
        });
        const body = await parse(res);
        if (res.ok && body.success && adopt(body.data)) return true;
        clearSession();
        return false;
      } catch {
        return false;
      } finally {
        refreshing = null;
      }
    })();
  }
  return refreshing;
}

async function ensureToken() {
  const soon = Date.now() / 1000 + 45;
  if (state.token && state.expiresAt > soon) return true;
  return refresh();
}

// request("GET", "/api/user/self") -> body.data, or throws ApiError.
export async function request(method, path, { body, query, auth = true, headers = {}, raw = false, signal } = {}) {
  let url = path;
  if (query) {
    const params = new URLSearchParams();
    for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== null && v !== "") params.set(k, v);
    const qs = params.toString();
    if (qs) url += (url.includes("?") ? "&" : "?") + qs;
  }
  const send = () => fetch(url, {
    method, signal, credentials: "same-origin",
    headers: {
      Accept: "application/json",
      ...(body !== undefined ? { "Content-Type": "application/json" } : {}),
      ...(auth && state.token ? { Authorization: `Bearer ${state.token}` } : {}),
      ...headers,
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });

  if (auth && !(await ensureToken())) {
    onSessionLost();
    throw new ApiError("Your session has ended. Sign in again.", { status: 401, code: "AUTH_UNAUTHORIZED" });
  }
  let res = await send();
  if (auth && res.status === 401) {
    if (await refresh()) res = await send();
    if (res.status === 401) {
      clearSession();
      onSessionLost();
      throw new ApiError("Your session has ended. Sign in again.", { status: 401, code: "AUTH_UNAUTHORIZED" });
    }
  }
  if (raw) {
    if (!res.ok) throw failure(res, await parse(res));
    return res;
  }
  const data = await parse(res);
  if (!res.ok || data.success === false) throw failure(res, data);
  return data.data !== undefined ? data.data : data;
}

// ---- public -----------------------------------------------------------------

export async function loadStatus() {
  try {
    state.status = await request("GET", "/api/status", { auth: false });
  } catch {
    state.status = {};
  }
  return state.status;
}

// ---- account ----------------------------------------------------------------

function withTurnstile(path, turnstile) {
  return turnstile ? `${path}?turnstile=${encodeURIComponent(turnstile)}` : path;
}

export async function login(username, password, turnstile) {
  const res = await fetch(withTurnstile("/api/user/login", turnstile), {
    method: "POST", credentials: "same-origin",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify({ username, password }),
  });
  const body = await parse(res);
  if (!res.ok || body.success === false) throw failure(res, body);
  if (!adopt(body.data)) {
    // new-api answered with a second sign-in step (two-factor or passkey).
    throw new ApiError("This account needs an extra sign-in step that this console does not offer. Contact support.", { code: "LOGIN_STEP_UNSUPPORTED" });
  }
  return state.user;
}

export function register({ username, password, email, verificationCode }, turnstile) {
  return request("POST", withTurnstile("/api/user/register", turnstile), {
    auth: false,
    body: { username, password, password2: password, email: email || undefined, verification_code: verificationCode || undefined },
  });
}

export function sendEmailCode(email, turnstile) {
  return request("GET", "/api/verification", { auth: false, query: { email, turnstile } });
}

export function sendPasswordReset(email, turnstile) {
  return request("GET", "/api/reset_password", { auth: false, query: { email, turnstile } });
}

// Resolves to the new password generated by the gateway.
export function completePasswordReset(email, token) {
  return request("POST", "/api/user/reset", { auth: false, body: { email, token } });
}

export async function logout() {
  try {
    await fetch("/api/user/auth/logout", { method: "POST", credentials: "same-origin", headers: { Accept: "application/json" } });
  } finally {
    clearSession();
  }
}

export async function loadSelf() {
  state.user = await request("GET", "/api/user/self");
  return state.user;
}

export function updateProfile(fields) { return request("PUT", "/api/user/self", { body: fields }); }

// new-api asks for a short-lived proof of the current password before it accepts a
// new one, and answers the change with a fresh session.
export async function changePassword(current, next) {
  const proof = await request("POST", "/api/verify", {
    body: { method: "password", scope: "account.password.change", password: current },
  });
  const data = await request("PUT", "/api/user/self", {
    body: { password: next, original_password: current },
    headers: { "X-Security-Proof": proof.proof_token },
  });
  adopt(data);
}

// ---- keys -------------------------------------------------------------------

export function listKeys(page = 1, size = 50) { return request("GET", "/api/token/", { query: { p: page, size } }); }
export function createKey(key) { return request("POST", "/api/token/", { body: key }); }
export function updateKey(key) { return request("PUT", "/api/token/", { body: key }); }
export function setKeyStatus(id, status) { return request("PUT", "/api/token/?status_only=true", { body: { id, status } }); }
export function deleteKey(id) { return request("DELETE", `/api/token/${encodeURIComponent(id)}`); }
export async function revealKey(id) {
  const data = await request("POST", `/api/token/${encodeURIComponent(id)}/key`);
  return `sk-${data.key}`;
}

// ---- usage, models, billing ---------------------------------------------------

export function listLogs(query) { return request("GET", "/api/log/self", { query }); }
export function usageData(start, end) { return request("GET", "/api/data/self", { query: { start_timestamp: start, end_timestamp: end } }); }
export function userModels() { return request("GET", "/api/user/models"); }
export async function pricing() {
  const res = await request("GET", "/api/pricing", { raw: true });
  return res.json();
}
export function topupInfo() { return request("GET", "/api/user/topup/info"); }
export function redeem(code) { return request("POST", "/api/user/topup", { body: { key: code } }); }

// Streamed chat completion for the playground; returns the fetch Response.
export function playground(payload, signal) {
  return request("POST", "/pg/chat/completions", { body: payload, raw: true, signal, headers: { Accept: "text/event-stream" } });
}
