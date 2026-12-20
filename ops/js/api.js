// Client for the operator console: the gateway's full admin API at /api/ and the billing
// service's operator endpoints at /api/billing/, both same-origin through ops-proxy.
//
// Session model: the same as the customer console (web/console/js/api.js). Signing in sets
// an HttpOnly refresh cookie scoped to /api/user/auth and returns a 15-minute access token.
// The token lives in this module only; after a reload it is re-issued from the cookie.
// Nothing secret is written to storage, and a step-up proof is used once and dropped.
//
// Differences from the customer client, and why:
//   - the second sign-in step (authenticator code) is supported: root should have it;
//   - accounts below admin (role 10) are refused: this console is for operators only;
//   - errors carry an operator sentence that may quote the server's own message.
import { loadStatus as loadSharedStatus } from "/shared/api.js";

export const ROLE_ADMIN = 10;
export const ROLE_ROOT = 100;

// The page reads `message` as it is (friendly). status, code and requestId stay for logic.
export class ApiError extends Error {
  constructor(message, { status = 0, code = "", requestId = "", serverMessage = "" } = {}) {
    super(message);
    this.friendly = true;
    this.status = status;
    this.code = code;
    this.requestId = requestId;
    this.serverMessage = serverMessage;
  }
}

function sentence(text) {
  const t = String(text || "").trim();
  if (!t) return "";
  return /[.!?]$/.test(t) ? t : `${t}.`;
}

// The operator reads the server's message where it helps; known codes get our own words.
function operatorText(status, code, serverMessage, path) {
  const billing = path.startsWith("/api/billing/");
  if (code === "NETWORK") return "No connection to the console's server. Check the tailnet connection and try again.";
  if (["AUTH_UNAUTHORIZED", "AUTH_SESSION_REVOKED", "AUTH_TOKEN_EXPIRED"].includes(code)) return "Your session has ended. Sign in again.";
  if (code === "AUTH_SESSION_LIMIT") return "This account has too many open sessions. Sign out old sessions in the built-in dashboard, then sign in again.";
  if (code === "AUTH_SESSION_ISSUANCE_LIMIT") return "This account signed in too often today. Wait, or raise the session limit on the server.";
  if (code === "AUTH_INSUFFICIENT_PRIVILEGE" || code === "ACCESS_TOKEN_SCOPE_DENIED") return "This account may not do that. Sign in as root.";
  if (code === "AUTH_USER_DISABLED") return "This account is disabled.";
  if (code === "SECURITY_VERIFICATION_FAILED") return "That password or code is wrong. Try again.";
  if (code === "SECURITY_VERIFICATION_LOCKED") return "Too many wrong codes. Wait a few minutes, then try again.";
  if (code === "SECURITY_PROOF_METHOD_MISMATCH" || code === "SECURITY_METHOD_UNAVAILABLE") {
    return "This action needs an authenticator code. Turn on two-factor sign-in for this account first.";
  }
  if (code.startsWith("SECURITY_PROOF_")) return "The confirmation expired or did not match. Try again.";
  if (status === 429) return "Too many requests. The server allows about 20 sign-ins and confirmations per 20 minutes. Wait a moment and try again.";
  if (billing && (status === 502 || status === 503 || status === 504)) {
    // ops-proxy's own 502 page and the service's provider errors both carry a sentence
    return sentence(serverMessage) || "The billing service is not answering. Check that it is running, then try again.";
  }
  if (status === 502 || status === 503 || status === 504) return "The server is not answering. It may be restarting. Try again in a few seconds.";
  if (status >= 500) return sentence(serverMessage) ? `The server had an error: ${sentence(serverMessage)}` : `The server had an error (HTTP ${status}).`;
  if (status === 404 && !serverMessage) return billing ? "The billing service does not know this address. Check that ops-proxy and billing are up to date." : "Not found.";
  return sentence(serverMessage) || `The request failed (HTTP ${status}).`;
}

async function net(url, init) {
  try {
    return await fetch(url, init);
  } catch (err) {
    if (err && err.name === "AbortError") throw err;
    throw new ApiError(operatorText(0, "NETWORK", "", url), { code: "NETWORK" });
  }
}

async function parse(res) {
  const text = await res.text();
  try { return text ? JSON.parse(text) : {}; } catch {
    // an HTML error page (a proxy in between) says nothing an operator can use
    return { success: false, message: /^\s*</.test(text) ? "" : text.slice(0, 200) };
  }
}

function failure(res, body, path) {
  const serverMessage = String(body?.message || body?.error?.message || "");
  const rawCode = body?.code || body?.error?.code || body?.error?.type || "";
  const code = typeof rawCode === "string" ? rawCode : "";
  const requestId = res.headers.get("x-oneapi-request-id") || res.headers.get("x-request-id") || "";
  return new ApiError(operatorText(res.status, code, serverMessage, path), { status: res.status, code, requestId, serverMessage });
}

const state = { token: "", expiresAt: 0, user: null, status: null };
let refreshing = null;
let onSessionLost = () => {};

export function setSessionLostHandler(fn) { onSessionLost = fn; }
export function currentUser() { return state.user; }
export function siteStatus() { return state.status || {}; }
export function isRoot() { return (state.user?.role || 0) >= ROLE_ROOT; }

// Notice for an account that may not use this console; the session it opened is ended.
export class RoleRefused extends ApiError {
  constructor() {
    super("This console is for administrators. Sign in with the root account.", { code: "OPS_ROLE_REFUSED" });
  }
}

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

const wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

// Re-issue the access token from the refresh cookie.
//   true    signed in as an administrator
//   false   no session (or a customer's session, which this console leaves alone)
//   throws  the server could not be asked; nothing is cleared
export function refresh() {
  // The gateway sets the script-readable hint cookie new_api_has_session next to the
  // HttpOnly refresh cookie. Without it there is no session to refresh, so the browser is
  // spared a request that can only answer 401.
  if (!/(?:^|;\s*)new_api_has_session=/.test(document.cookie)) {
    clearSession();
    return Promise.resolve(false);
  }
  if (!refreshing) {
    refreshing = (async () => {
      try {
        for (let attempt = 0; attempt < 2; attempt += 1) {
          const res = await net("/api/user/auth/refresh", {
            method: "POST", credentials: "same-origin", headers: { Accept: "application/json" },
          });
          const body = await parse(res);
          // Two tabs refreshing at once: the loser is told to retry with the cookie it now has.
          if (res.status === 409 && body.code === "AUTH_REFRESH_RACE" && attempt === 0) { await wait(300); continue; }
          if (res.ok && body.success && body.data?.access_token) {
            // The refresh cookie is shared with the built-in dashboard on the same host; a
            // customer signed in there is not an operator here.
            if ((Number(body.data.user?.role) || 0) < ROLE_ADMIN) { clearSession(); return false; }
            adopt(body.data);
            return true;
          }
          if (res.status === 429 || res.status >= 500) throw failure(res, body, "/api/user/auth/refresh");
          clearSession();
          return false;
        }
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
  if (state.token && state.expiresAt > Date.now() / 1000 + 45) return true;
  return refresh();
}

// Model providers' own 401 bodies carry an {error:{...}} object (channel tests pass them
// on); the gateway's session refusals do not.
async function isSessionRefusal(res) {
  try {
    const body = await res.clone().json();
    return !(body && body.error && typeof body.error === "object");
  } catch {
    return true;
  }
}

function withQuery(path, query) {
  if (!query) return path;
  const params = new URLSearchParams();
  for (const [k, v] of Object.entries(query)) {
    if (v === undefined || v === null || v === "") continue;
    if (Array.isArray(v)) v.forEach((item) => params.append(k, item)); else params.set(k, v);
  }
  const qs = params.toString();
  return qs ? `${path}${path.includes("?") ? "&" : "?"}${qs}` : path;
}

// request("GET", "/api/channel/", { query }) -> body.data (or the whole body when the
// endpoint answers without data), or throws ApiError.
export async function request(method, path, { body, query, auth = true, headers = {}, raw = false, signal } = {}) {
  const url = withQuery(path, query);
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
  if (auth && !(await ensureToken())) {
    onSessionLost();
    throw new ApiError("Your session has ended. Sign in again.", { status: 401, code: "AUTH_UNAUTHORIZED" });
  }
  let res = await send();
  if (auth && res.status === 401 && await isSessionRefusal(res)) {
    // A request that carries a step-up proof is never replayed: the proof is single-use.
    if (!headers["X-Security-Proof"] && await refresh()) res = await send();
    if (res.status === 401 && await isSessionRefusal(res)) {
      const parsed = await parse(res.clone());
      if (!headers["X-Security-Proof"] || !state.token) {
        clearSession();
        onSessionLost();
        throw new ApiError("Your session has ended. Sign in again.", { status: 401, code: "AUTH_UNAUTHORIZED" });
      }
      throw failure(res, parsed, path);
    }
  }
  if (raw) {
    if (!res.ok) throw failure(res, await parse(res), path);
    return res;
  }
  const data = await parse(res);
  if (!res.ok || data.success === false) throw failure(res, data, path);
  return data.data !== undefined ? data.data : data;
}

// ---- session ---------------------------------------------------------------------

// Fills both this module's status and the shared console module's (ui.js reads
// quota_per_unit through it), with one request.
export async function loadStatus() {
  state.status = await loadSharedStatus();
  return state.status;
}

function withTurnstile(path, turnstile) {
  return turnstile ? `${path}?turnstile=${encodeURIComponent(turnstile)}` : path;
}

async function postAuth(path, payload) {
  const res = await net(path, {
    method: "POST", credentials: "same-origin",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const body = await parse(res);
  if (!res.ok || body.success === false) throw failure(res, body, path);
  return body.data || {};
}

async function acceptBundle(data) {
  adopt(data);
  if ((Number(state.user?.role) || 0) < ROLE_ADMIN) {
    // The session was opened by this form: end it so no customer session stays behind.
    try { await logout(); } catch { clearSession(); }
    throw new RoleRefused();
  }
  return { user: state.user };
}

// login() -> { user } when signed in, or { challenge: { flowToken, methods, expiresAt } }
// when the account needs its authenticator code (then call loginCode()).
export async function login(username, password, turnstile) {
  const data = await postAuth(withTurnstile("/api/user/login", turnstile), { username, password });
  if (data.require_verification) {
    return {
      challenge: {
        flowToken: data.flow_token,
        expiresAt: Number(data.expires_at) || 0,
        methods: (data.methods || []).filter((m) => m && m.available !== false).map((m) => m.method),
      },
    };
  }
  if (!data.access_token) throw new ApiError("The server answered the sign-in in a way this console does not know. Use the built-in dashboard.");
  return acceptBundle(data);
}

// The second step: a 6-digit authenticator code or a backup code.
export async function loginCode(flowToken, code) {
  const data = await postAuth("/api/user/login/2fa", { flow_token: flowToken, code, method: "2fa" });
  if (!data.access_token) throw new ApiError("The server did not finish the sign-in. Start again.");
  return acceptBundle(data);
}

// Ends the session at the server. Keeps the session (and throws) when the server did not
// confirm, because the cookie would still sign this browser in.
export async function logout() {
  const res = await net("/api/user/auth/logout", {
    method: "POST", credentials: "same-origin",
    headers: { Accept: "application/json", ...(state.token ? { Authorization: `Bearer ${state.token}` } : {}) },
  });
  const body = await parse(res);
  if (res.status !== 401 && (!res.ok || body.success === false)) throw failure(res, body, "/api/user/auth/logout");
  clearSession();
}

export async function loadSelf() {
  const user = await request("GET", "/api/user/self");
  state.user = { ...(state.user || {}), ...user };
  return state.user;
}

// ---- step-up proof ------------------------------------------------------------------

// Which methods the server accepts for a scope: ["password"], ["2fa"], or [] (none).
export async function verifyMethods(scope) {
  const data = await request("GET", "/api/verify/methods", { query: { scope } });
  return (data.methods || []).filter((m) => m && m.available !== false).map((m) => m.method);
}

// A one-minute, single-use proof bound to this session, the scope and the context.
export async function verify({ scope, context, method, secret }) {
  const body = { method, scope };
  if (context) body.context = context;
  if (method === "password") body.password = secret; else body.code = secret;
  const data = await request("POST", "/api/verify", { body });
  return data.proof_token;
}

const proofHeader = (proof) => (proof ? { "X-Security-Proof": proof } : {});

// ---- account security -------------------------------------------------------------

export function twoFactorStatus() { return request("GET", "/api/user/2fa/status"); }
export function sessions() { return request("GET", "/api/user/sessions"); }
export function revokeOtherSessions() { return request("POST", "/api/user/sessions/revoke-others"); }

// ---- providers (channels) -----------------------------------------------------------

export function channels(query) { return request("GET", "/api/channel/", { query }); }
export function searchChannels(query) { return request("GET", "/api/channel/search", { query }); }
export function channel(id) { return request("GET", `/api/channel/${encodeURIComponent(id)}`); }
export function createChannel(body) { return request("POST", "/api/channel/", { body }); }
export function updateChannel(body) { return request("PUT", "/api/channel/", { body }); }
export function setChannelStatus(id, status) { return request("POST", `/api/channel/${encodeURIComponent(id)}/status`, { body: { status } }); }
export function deleteChannel(id) { return request("DELETE", `/api/channel/${encodeURIComponent(id)}`); }
export function testChannel(id, model) {
  return request("GET", `/api/channel/test/${encodeURIComponent(id)}`, { query: { model } });
}
// One provider's balance. Never the "all" variant: it disables providers that read zero.
export function channelBalance(id) { return request("GET", `/api/channel/update_balance/${encodeURIComponent(id)}`); }
export function fetchStoredModels(id) { return request("GET", `/api/channel/fetch_models/${encodeURIComponent(id)}`); }
export function fetchModels({ baseUrl, type, key }) {
  return request("POST", "/api/channel/fetch_models", { body: { base_url: baseUrl, type, key } });
}
export function defaultBaseUrls() { return request("GET", "/api/channel/default_base_urls"); }
export function enabledModels() { return request("GET", "/api/channel/models_enabled"); }

// ---- models and prices ----------------------------------------------------------------

export function modelPricing(models) { return request("GET", "/api/option/model_pricing", { query: models ? { model: models } : undefined }); }
export function previewPricing(modelName, pricing) {
  return request("POST", "/api/option/model_pricing/preview", { body: { model_name: modelName, pricing } });
}
// changes: [{ model_name, expected_version, pricing }] — pricing replaces the model's set.
export function patchPricing(changes) { return request("PATCH", "/api/option/model_pricing", { body: { changes } }); }
export async function publicPricing() {
  const res = await request("GET", "/api/pricing", { raw: true });
  return res.json();
}

// ---- options (root) -------------------------------------------------------------------

export async function options() {
  const rows = await request("GET", "/api/option/");
  const out = {};
  for (const row of rows || []) out[row.key] = row.value;
  return out;
}
export function setOption(key, value) { return request("PUT", "/api/option/", { body: { key, value } }); }
export function topupInfo() { return request("GET", "/api/user/topup/info"); }
export function confirmCompliance() { return request("POST", "/api/option/payment_compliance", { body: { confirmed: true } }); }
export function statusTest() { return request("GET", "/api/status/test"); }

// ---- customers ---------------------------------------------------------------------------

export function users(query) { return request("GET", "/api/user/", { query }); }
export function searchUsers(query) { return request("GET", "/api/user/search", { query }); }
export function user(id) { return request("GET", `/api/user/${encodeURIComponent(id)}`); }
export function createUser(body, proof) { return request("POST", "/api/user/", { body, headers: proofHeader(proof) }); }
// The server writes username, display_name, group and remark every time: send all four.
export function updateUser({ id, username, display_name: displayName, group, remark }) {
  return request("PUT", "/api/user/", { body: { id, username, display_name: displayName, group, remark } });
}
// Credit: mode "add" or "subtract", value in gateway units (a positive integer). No proof.
export function adjustCredit(id, mode, value) {
  return request("POST", "/api/user/manage", { body: { id, action: "add_quota", mode, value } });
}
// disable / enable, with a proof of scope admin.user.manage for the same action.
export function manageUser(id, action, proof) {
  return request("POST", "/api/user/manage", { body: { id, action }, headers: proofHeader(proof) });
}
export function groups() { return request("GET", "/api/group/"); }

// ---- logs and statistics ----------------------------------------------------------------

export function logs(query) { return request("GET", "/api/log/", { query }); }
export function logStat(query) { return request("GET", "/api/log/stat", { query }); }
export function usageData(query) { return request("GET", "/api/data/", { query }); }

// ---- top-up codes ---------------------------------------------------------------------------

export function codes(query) { return request("GET", "/api/redemption/", { query }); }
export function searchCodes(query) { return request("GET", "/api/redemption/search", { query }); }
// -> an array of new code strings
export function createCodes({ name, count, quota, expiredTime }) {
  return request("POST", "/api/redemption/", { body: { name, count, quota, expired_time: expiredTime } });
}
export function setCodeStatus(id, status) { return request("PUT", "/api/redemption/?status_only=true", { body: { id, status } }); }
export function deleteCode(id) { return request("DELETE", `/api/redemption/${encodeURIComponent(id)}`); }

// ---- personal access tokens (service account setup) -----------------------------------------

export function accessTokenCatalog() { return request("GET", "/api/user/access_tokens/catalog"); }
export function accessTokens() { return request("GET", "/api/user/access_tokens"); }
export function createAccessToken({ name, scopes, expiresAt }, proof) {
  return request("POST", "/api/user/access_tokens", { body: { name, scopes, expires_at: expiresAt }, headers: proofHeader(proof) });
}

// ---- billing service (operator port, through ops-proxy) ------------------------------------

export function billingStatus() { return request("GET", "/api/billing/status"); }
export function billingSummary(days) { return request("GET", "/api/billing/summary", { query: { days } }); }
export function billingOrders(query) { return request("GET", "/api/billing/orders", { query }); }
export function billingOrder(id) { return request("GET", `/api/billing/orders/${encodeURIComponent(id)}`); }
export function billingRecheck(id) { return request("POST", `/api/billing/orders/${encodeURIComponent(id)}/recheck`); }
// action: "credit" | "mark_credited" | "cancel" (closes the order for good); note required
export function billingResolve(id, action, note) {
  return request("POST", `/api/billing/orders/${encodeURIComponent(id)}/resolve`, { body: { action, note } });
}
// The operator has handled what the order's alert said; note required. The status is unchanged.
export function billingClearAlert(id, note) {
  return request("POST", `/api/billing/orders/${encodeURIComponent(id)}/clear-alert`, { body: { note } });
}
export function billingReverse(id, { units, currentBalanceUnits, note }) {
  return request("POST", `/api/billing/orders/${encodeURIComponent(id)}/reverse`, {
    body: { units, current_balance_units: currentBalanceUnits, note },
  });
}
