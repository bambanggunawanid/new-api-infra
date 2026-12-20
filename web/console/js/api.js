// Client for the customer endpoints that the web door allowlists
// (see compose/edge-proxy/default.conf, map $web_api_allowed).
//
// Session model (new-api): signing in sets an HttpOnly refresh cookie scoped to
// /api/user/auth and returns a short-lived access token. The access token lives in
// memory only; after a reload it is re-issued from the cookie. Nothing secret is ever
// written to localStorage.

// message is the gateway's own sentence (kept for debugging); the console never prints it.
// What the customer reads comes from errorText() in ui.js, which maps status and code.
export class ApiError extends Error {
  constructor(message, { status = 0, code = "", requestId = "" } = {}) {
    super(message);
    this.status = status;
    this.code = code;
    this.requestId = requestId;
  }
}

// fetch() that reports a dropped connection as an ApiError with code "NETWORK".
async function net(url, init) {
  try {
    return await fetch(url, init);
  } catch (err) {
    if (err && err.name === "AbortError") throw err;
    throw new ApiError("No connection.", { code: "NETWORK" });
  }
}

const state = { token: "", expiresAt: 0, user: null, status: null };
let refreshing = null;
let onSessionLost = () => {};

export function setSessionLostHandler(fn) { onSessionLost = fn; }
export function currentUser() { return state.user; }
export function siteStatus() { return state.status || {}; }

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
  const code = body?.code || body?.error?.code || body?.error?.type || "";
  const requestId = res.headers.get("x-oneapi-request-id") || res.headers.get("x-request-id") || "";
  return new ApiError(message, { status: res.status, code: typeof code === "string" ? code : "", requestId });
}

// Re-issue the access token from the refresh cookie.
//   resolves true    signed in
//   resolves false   the gateway says there is no session (the state is cleared first)
//   rejects          the question could not be asked: no connection, 429, or a 5xx while the
//                    gateway restarts. The session may well be alive, so nothing is cleared
//                    and the caller shows an ordinary error with "Try again".
export function refresh() {
  // The gateway sets the script-readable hint cookie new_api_has_session next to the
  // HttpOnly refresh cookie. Without it there is no session to refresh, so a signed-out
  // visitor is spared a request that can only answer 401 (and an error in the console).
  if (!/(?:^|;\s*)new_api_has_session=/.test(document.cookie)) {
    clearSession();
    return Promise.resolve(false);
  }
  if (!refreshing) {
    refreshing = (async () => {
      try {
        const res = await net("/api/user/auth/refresh", {
          method: "POST", credentials: "same-origin", headers: { Accept: "application/json" },
        });
        const body = await parse(res);
        if (res.ok && body.success && adopt(body.data)) return true;
        if (res.status === 429 || res.status >= 500) throw failure(res, body);
        clearSession();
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

// A 401 is a session question unless it comes from the model relay (the Playground). The
// relay passes a model provider's own status through with an {error:{...}} body; the
// gateway's session refusals are {success:false, code:"AUTH_..."}. A provider's 401 must
// reach the page as an ordinary error, not sign the customer out.
async function isSessionRefusal(res) {
  try {
    const body = await res.clone().json();
    return !(body && body.error && typeof body.error === "object");
  } catch {
    return true;
  }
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
  const send = () => net(url, {
    method, signal, credentials: "same-origin",
    headers: {
      Accept: "application/json",
      ...(body !== undefined ? { "Content-Type": "application/json" } : {}),
      ...(auth && state.token ? { Authorization: `Bearer ${state.token}` } : {}),
      ...headers,
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });

  // ensureToken() and refresh() reject when the gateway could not be asked; that error goes
  // to the caller as it is. Only a session the gateway has ended reaches onSessionLost, and
  // the state is cleared before it is called.
  if (auth && !(await ensureToken())) {
    onSessionLost();
    throw new ApiError("Your session has ended. Sign in again.", { status: 401, code: "AUTH_UNAUTHORIZED" });
  }
  let res = await send();
  if (auth && res.status === 401 && await isSessionRefusal(res)) {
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
  const res = await net(withTurnstile("/api/user/login", turnstile), {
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

// Ends the session at the gateway (it drops the refresh cookie). Throws, and keeps the
// session, when the gateway did not confirm: the cookie would still sign this browser in.
export async function logout() {
  const res = await net("/api/user/auth/logout", { method: "POST", credentials: "same-origin", headers: { Accept: "application/json" } });
  const body = await parse(res);
  // 401: the gateway has no session for this browser any more, which is what was asked for
  if (res.status !== 401 && (!res.ok || body.success === false)) throw failure(res, body);
  clearSession();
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
// Usage summary for a period: { quota, rpm, tpm }. quota is the exact spend in gateway units.
export function logStat(query) { return request("GET", "/api/log/self/stat", { query }); }
export function usageData(start, end) { return request("GET", "/api/data/self", { query: { start_timestamp: start, end_timestamp: end } }); }
export function userModels() { return request("GET", "/api/user/models"); }
export async function pricing() {
  const res = await request("GET", "/api/pricing", { raw: true });
  return res.json();
}
export function topupInfo() { return request("GET", "/api/user/topup/info"); }
export function redeem(code) { return request("POST", "/api/user/topup", { body: { key: code } }); }

// ---- payments (our billing service behind /api/pay/, same envelope as the gateway) ----
// The service checks the same bearer token with the gateway and answers 401 only when the
// session is gone, so request()'s session rules apply unchanged. Amounts are whole rupiah.

// What can be paid and how. Works signed out too, so it is asked without the token.
// Works signed out. A signed-in customer's token is sent when one is held, so the answer
// can say that a receipt e-mail is already stored (needs_email false) and how much of the
// daily maximum is left; a stale token only yields the signed-out answer, never a 401.
export function payConfig() {
  const signedIn = state.token && state.expiresAt > Date.now() / 1000 + 5;
  return request("GET", "/api/pay/config", { auth: false, headers: signedIn ? { Authorization: `Bearer ${state.token}` } : {} });
}
// Tripay's payment channels that accept this amount; [] for providers that pick on their own page.
export function payChannels(amountIdr) { return request("GET", "/api/pay/channels", { query: { amount_idr: amountIdr } }); }
// { amount_idr, method: "bank" | "crypto", channel?, email?, phone?, accept_crypto_notice? } -> the order
export function createOrder(order) { return request("POST", "/api/pay/orders", { body: order }); }
export function listOrders(page = 1, size = 10) { return request("GET", "/api/pay/orders", { query: { page, size } }); }
export function getOrder(id) { return request("GET", `/api/pay/orders/${encodeURIComponent(id)}`); }
export function cancelOrder(id) { return request("POST", `/api/pay/orders/${encodeURIComponent(id)}/cancel`); }

// Streamed chat completion for the playground; returns the fetch Response.
export function playground(payload, signal) {
  return request("POST", "/pg/chat/completions", { body: payload, raw: true, signal, headers: { Accept: "text/event-stream" } });
}
