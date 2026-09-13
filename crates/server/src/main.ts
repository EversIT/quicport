import * as http from 'http';
import * as https from 'https';
import * as net from 'net';
import * as crypto from 'crypto';
import { URL } from 'url';
import { WebSocket, WebSocketServer } from 'ws';
import {
  decryptMessage,
  deriveTunnelKey,
  encryptMessage,
  MAX_BODY_BYTES,
  REQUEST_TIMEOUT_MS,
  TunnelMessage,
  TunnelRequestMessage,
  TunnelRouteSettings,
} from '@eversit/tunnel-protocol';

const PORT = parseInt(process.env['PORT'] ?? '8080', 10);
// Loopback-only port serving Caddy's on-demand-TLS "ask" callback (see
// checkHostnameExists) - never exposed on the public listener, so it can't
// be used to enumerate which hostnames are configured or to spam the
// backend with lookups from the internet.
const INTERNAL_PORT = parseInt(process.env['INTERNAL_PORT'] ?? '8081', 10);
// Public, mTLS-only control-plane listener carrying the /register
// WebSocket - deliberately separate from PORT (the plain-HTTP proxy
// listener behind Caddy) so client-cert enforcement can't be silently lost
// to a reverse-proxy config mistake. See scripts/tunnel-ca-setup.js and
// this file's "control-plane TLS" section below.
const CONTROL_TLS_PORT = parseInt(
  process.env['CONTROL_TLS_PORT'] ?? '8443',
  10,
);
// Backend base URL used to validate connection tokens server-to-server (see
// TunnelsController#validate) - not the public-facing frontend URL.
const BACKEND_URL = process.env['BACKEND_URL'] ?? 'http://localhost:3000';
// This process's own public hostname (e.g. "tunnel.eversit.de") - the same
// value operators set as the backend's TUNNEL_SERVER_HOSTNAME, since that's
// what every route's CNAME already points at. Requests whose Host header
// matches this are eligible for the bootstrap endpoint below (see
// handleHttpRequest) and are allowed through Caddy's on-demand-TLS "ask"
// callback (see checkHostnameExists) even though they're not a customer
// route - so `docker run ... --token xxx` has a real hostname to reach
// without needing its own dedicated DNS entry.
const PUBLIC_HOSTNAME = process.env['PUBLIC_HOSTNAME'];
// Shared secret sent with every backend call this process makes, checked by
// TunnelInternalGuard - restricts /tunnels/validate, /tunnels/routes/
// hostname-exists and /tunnels/internal/metrics to this process even
// though they're otherwise unauthenticated (the token/hostname alone are
// already unguessable, this is defense in depth). Unset only for local dev.
const TUNNEL_INTERNAL_SECRET = process.env['TUNNEL_INTERNAL_SECRET'];
// Trust X-Forwarded-For for rate-limiting decisions - only enable behind a
// reverse proxy (e.g. Caddy) that overwrites rather than appends to it,
// otherwise a client can spoof its way around the limit.
const TRUST_PROXY = process.env['TRUST_PROXY'] === 'true';
const RATE_LIMIT_PER_MINUTE = parseInt(
  process.env['RATE_LIMIT_PER_MINUTE'] ?? '300',
  10,
);
const METRICS_PUSH_INTERVAL_MS = 30_000;
// Routes are otherwise only ever loaded once, at connect time (see
// handleRegistration) - without this, a route added/changed/removed
// through the dashboard while a client is already connected never takes
// effect until that client happens to reconnect. See refreshRoutes below.
const ROUTE_REFRESH_INTERVAL_MS = 15_000;
// Faster than the metrics push - the live-log tab should feel live.
const LOGS_PUSH_INTERVAL_MS = 3_000;

interface PendingRequest {
  resolve: (message: {
    status: number;
    headers: Record<string, string>;
    bodyBase64: string | null;
  }) => void;
  reject: (err: Error) => void;
  timeout: NodeJS.Timeout;
}

interface IngressRule {
  pathPrefix: string;
  localTarget: string;
  priority: number;
}

interface HttpTunnelRoute {
  protocol: 'HTTP';
  hostname: string;
  localTarget: string;
  ingressRules: IngressRule[];
  settings?: TunnelRouteSettings;
}

interface TcpTunnelRoute {
  protocol: 'TCP';
  remotePort: number;
  localTarget: string;
}

interface ReplicaInfo {
  id: string;
  hostname: string;
  platform: string;
  arch: string;
  originIp: string;
  connectedAt: string;
}

interface ClientConnection {
  socket: WebSocket;
  tunnelId: string;
  // Self-reported by tunnel-client at registration (see handleRegistration)
  // - purely informational for the dashboard's Overview tab, never used
  // for any security/routing decision.
  replica: ReplicaInfo;
  // Derived from this connection's plaintext token (see deriveTunnelKey) -
  // every message sent/received on this socket is wrapped with it. Never
  // persisted, only held for the lifetime of this in-memory connection.
  key: Buffer;
  // A single tunnel-client connection can carry several HTTP routes
  // (subdomains) at once, each forwarding to its own address on the
  // client's network - see TunnelsService#addRoute, managed entirely
  // through the dashboard.
  routes: Map<string, HttpTunnelRoute>;
  pending: Map<string, PendingRequest>;
  // TCP routes this connection (one of possibly several HA replicas) is
  // registered for, keyed by their dedicated public port - the listener
  // itself is shared module-level state, see ensureTcpListener.
  tcpRoutes: Map<number, TcpTunnelRoute>;
  // Public-facing sockets for currently-open TCP streams, keyed by the
  // stream id sent in tcp-open/tcp-data/tcp-close messages.
  tcpSockets: Map<string, net.Socket>;
}

/**
 * Several tunnel-client replicas (same token/cert, run as separate
 * processes by the operator for HA) can all register the same
 * hostname/port at once - requests round-robin across whichever are
 * currently connected, and a replica that disconnects is removed from its
 * entries immediately, so the next request/connection simply skips it
 * (automatic failover for new work; an in-flight request isn't retried on
 * a different replica, see tunnel-server's README).
 */
class RoundRobinRegistry<K> {
  private readonly members = new Map<K, ClientConnection[]>();
  private readonly cursors = new Map<K, number>();

  add(key: K, connection: ClientConnection) {
    const list = this.members.get(key);
    if (list) {
      if (!list.includes(connection)) list.push(connection);
    } else {
      this.members.set(key, [connection]);
    }
  }

  remove(key: K, connection: ClientConnection) {
    const list = this.members.get(key);
    if (!list) return;
    const next = list.filter((c) => c !== connection);
    if (next.length === 0) {
      this.members.delete(key);
      this.cursors.delete(key);
    } else {
      this.members.set(key, next);
    }
  }

  pick(key: K): ClientConnection | undefined {
    const list = this.members.get(key);
    if (!list || list.length === 0) return undefined;
    const cursor = this.cursors.get(key) ?? 0;
    this.cursors.set(key, (cursor + 1) % list.length);
    return list[cursor % list.length];
  }

  count(key: K): number {
    return this.members.get(key)?.length ?? 0;
  }
}

// One entry per currently-registered HTTP hostname; several connections
// (HA replicas) can share one entry.
const connections = new RoundRobinRegistry<string>();
// Same idea for TCP routes, keyed by their dedicated public port instead of
// a hostname.
const tcpPortOwners = new RoundRobinRegistry<number>();
// Live connections grouped by tunnelId, purely for the connectedReplicas
// metric - see pushMetricsLoop below.
const connectionsByTunnel = new Map<string, Set<ClientConnection>>();
// Cumulative per-tunnel counters for this tunnel-server process's lifetime
// (not persisted here - pushed to the backend, which is the durable copy).
const tunnelMetrics = new Map<
  string,
  { requestsTotal: number; errorsTotal: number }
>();

function bumpMetric(tunnelId: string, field: 'requestsTotal' | 'errorsTotal') {
  const current = tunnelMetrics.get(tunnelId) ?? {
    requestsTotal: 0,
    errorsTotal: 0,
  };
  current[field] += 1;
  tunnelMetrics.set(tunnelId, current);
}

// Bytes proxied (both directions) since the last successful metrics push -
// billed by usage, so pushed as a DELTA and only cleared once the backend
// has it (a restart loses at most one push interval, not the whole total).
const tunnelBytes = new Map<string, number>();

function bumpBytes(tunnelId: string, n: number) {
  if (n > 0) tunnelBytes.set(tunnelId, (tunnelBytes.get(tunnelId) ?? 0) + n);
}

interface LogEntry {
  time: string;
  type: 'http' | 'tcp-open' | 'tcp-close';
  method?: string;
  path?: string;
  status?: number;
  remotePort?: number;
  durationMs?: number;
}

// Accumulates since the last push (see pushLogs), then is cleared - this is
// the outgoing queue, not a retained history (the backend keeps the
// retained, pollable copy - see TunnelsService#recordLogs/getLogs).
const pendingLogs = new Map<string, LogEntry[]>();
const MAX_PENDING_LOG_ENTRIES = 500;

function appendLog(tunnelId: string, entry: LogEntry) {
  const queue = pendingLogs.get(tunnelId) ?? [];
  queue.push(entry);
  if (queue.length > MAX_PENDING_LOG_ENTRIES)
    queue.splice(0, queue.length - MAX_PENDING_LOG_ENTRIES);
  pendingLogs.set(tunnelId, queue);
}

// Self-reported replica metadata headers (see apps/tunnel-client) come in
// as string | string[] | undefined like any Node header - normalize to a
// single string or undefined.
function firstHeader(
  req: http.IncomingMessage,
  name: string,
): string | undefined {
  const value = req.headers[name];
  return Array.isArray(value) ? value[0] : value;
}

function hostnameFromHost(host: string | undefined): string | null {
  if (!host) return null;
  return host.split(':')[0].toLowerCase();
}

function internalHeaders(): Record<string, string> {
  const headers: Record<string, string> = {
    'content-type': 'application/json',
  };
  if (TUNNEL_INTERNAL_SECRET)
    headers['x-tunnel-internal-secret'] = TUNNEL_INTERNAL_SECRET;
  return headers;
}

interface ValidateTokenRoute {
  protocol: 'HTTP' | 'TCP';
  hostname: string | null;
  remotePort: number | null;
  localTarget: string;
  ingressRules: IngressRule[];
  settings?: TunnelRouteSettings;
}

async function validateToken(token: string): Promise<{
  valid: boolean;
  tunnelId?: string;
  routes?: ValidateTokenRoute[];
}> {
  try {
    const response = await fetch(`${BACKEND_URL}/api/v1/tunnels/validate`, {
      method: 'POST',
      headers: internalHeaders(),
      body: JSON.stringify({ token }),
    });
    if (!response.ok) return { valid: false };
    const data = (await response.json()) as {
      valid: boolean;
      tunnelId?: string;
      routes?: ValidateTokenRoute[];
    };
    return data;
  } catch {
    return { valid: false };
  }
}

interface BootstrapResult {
  valid: boolean;
  tunnelId?: string;
  serverUrl?: string;
  clientCert?: string;
  clientKey?: string;
  caCert?: string;
}

// Proxies to TunnelsController#bootstrap - lets a tunnel-client obtain a
// fresh client certificate/key from just its token, over the same public
// HTTPS endpoint (behind Caddy) that customer traffic rides, rather than
// the mTLS-only control-plane listener it can't reach without a
// certificate yet (chicken-and-egg). See handleHttpRequest's PUBLIC_HOSTNAME
// check for where this is wired up.
async function bootstrapConnection(token: string): Promise<BootstrapResult> {
  try {
    const response = await fetch(`${BACKEND_URL}/api/v1/tunnels/bootstrap`, {
      method: 'POST',
      headers: internalHeaders(),
      body: JSON.stringify({ token }),
    });
    if (!response.ok) return { valid: false };
    return (await response.json()) as BootstrapResult;
  } catch {
    return { valid: false };
  }
}

// Backs Caddy's on-demand TLS "ask" callback - without it, Caddy would
// attempt (and rate-limit itself against Let's Encrypt for) a certificate
// for *any* hostname someone points at this server's IP, not just real
// routes. See INTERNAL_PORT.
async function checkHostnameExists(hostname: string): Promise<boolean> {
  if (!hostname) return false;
  if (PUBLIC_HOSTNAME && hostname === PUBLIC_HOSTNAME) return true;
  try {
    const response = await fetch(
      `${BACKEND_URL}/api/v1/tunnels/routes/hostname-exists?hostname=${encodeURIComponent(hostname)}`,
      {
        headers: internalHeaders(),
      },
    );
    if (!response.ok) return false;
    const data = (await response.json()) as { exists: boolean };
    return !!data.exists;
  } catch {
    return false;
  }
}

async function pushMetrics(tunnelId: string) {
  const counters = tunnelMetrics.get(tunnelId) ?? {
    requestsTotal: 0,
    errorsTotal: 0,
  };
  const connections = connectionsByTunnel.get(tunnelId);
  const connectedReplicas = connections?.size ?? 0;
  const replicas = connections ? [...connections].map((c) => c.replica) : [];
  const bytesDelta = tunnelBytes.get(tunnelId) ?? 0;
  try {
    const res = await fetch(`${BACKEND_URL}/api/v1/tunnels/internal/metrics`, {
      method: 'POST',
      headers: internalHeaders(),
      body: JSON.stringify({
        tunnelId,
        connectedReplicas,
        replicas,
        bytesDelta,
        ...counters,
      }),
    });
    // Clear only what we just reported; anything counted since stays.
    tunnelBytes.set(tunnelId, (tunnelBytes.get(tunnelId) ?? 0) - bytesDelta);

    // Prepaid delinquency - the backend has suspended this tunnel; close
    // every live connection so nothing more is proxied until it's restored.
    const body = (await res.json().catch(() => null)) as {
      suspended?: boolean;
    } | null;
    if (body?.suspended) {
      const conns = connectionsByTunnel.get(tunnelId);
      if (conns?.size) {
        console.log(
          `[tunnel-server] tunnel ${tunnelId} suspended (billing) - dropping ${conns.size} connection(s)`,
        );
        for (const c of [...conns]) c.socket.close(4003, 'account suspended');
      }
    }
  } catch (err) {
    console.error(
      `[tunnel-server] failed to push metrics for tunnel ${tunnelId}: ${err}`,
    );
  }
}

setInterval(() => {
  // pushMetrics already catches its own errors (logged, not thrown) - no
  // unhandled rejection possible here.
  for (const tunnelId of connectionsByTunnel.keys()) {
    void pushMetrics(tunnelId);
  }
}, METRICS_PUSH_INTERVAL_MS).unref();

async function pushLogs(tunnelId: string, entries: LogEntry[]) {
  try {
    await fetch(`${BACKEND_URL}/api/v1/tunnels/internal/logs`, {
      method: 'POST',
      headers: internalHeaders(),
      body: JSON.stringify({ tunnelId, entries }),
    });
  } catch (err) {
    console.error(
      `[tunnel-server] failed to push logs for tunnel ${tunnelId}: ${err}`,
    );
  }
}

setInterval(() => {
  for (const [tunnelId, entries] of pendingLogs) {
    if (entries.length === 0) continue;
    pendingLogs.set(tunnelId, []);
    void pushLogs(tunnelId, entries);
  }
}, LOGS_PUSH_INTERVAL_MS).unref();

async function fetchRoutesForTunnel(
  tunnelId: string,
): Promise<ValidateTokenRoute[] | undefined> {
  try {
    const response = await fetch(
      `${BACKEND_URL}/api/v1/tunnels/${tunnelId}/routes/current`,
      { headers: internalHeaders() },
    );
    if (!response.ok) return undefined;
    const data = (await response.json()) as { routes?: ValidateTokenRoute[] };
    return data.routes;
  } catch (err) {
    console.error(
      `[tunnel-server] failed to refresh routes for tunnel ${tunnelId}: ${err}`,
    );
    return undefined;
  }
}

/**
 * Reconciles one already-connected client's routes against the latest DB
 * state (see ROUTE_REFRESH_INTERVAL_MS), so a route added/changed/removed
 * through the dashboard takes effect without the client reconnecting.
 * Diffs against what's currently registered rather than clearing and
 * re-adding everything, so an unrelated route's in-flight requests/open TCP
 * streams aren't disrupted by every refresh tick.
 */
function applyRoutes(
  connection: ClientConnection,
  routes: ValidateTokenRoute[],
) {
  const httpRoutes = routes.filter(
    (
      route,
    ): route is ValidateTokenRoute & { protocol: 'HTTP'; hostname: string } =>
      route.protocol === 'HTTP' && !!route.hostname,
  );
  const tcpRoutes = routes.filter(
    (
      route,
    ): route is ValidateTokenRoute & { protocol: 'TCP'; remotePort: number } =>
      route.protocol === 'TCP' && route.remotePort != null,
  );

  const nextHostnames = new Set(httpRoutes.map((r) => r.hostname));
  for (const hostname of [...connection.routes.keys()]) {
    if (!nextHostnames.has(hostname)) {
      connections.remove(hostname, connection);
      connection.routes.delete(hostname);
    }
  }
  for (const route of httpRoutes) {
    if (!connection.routes.has(route.hostname)) {
      connections.add(route.hostname, connection);
    }
    connection.routes.set(route.hostname, {
      protocol: 'HTTP',
      hostname: route.hostname,
      localTarget: route.localTarget,
      ingressRules: route.ingressRules,
      settings: route.settings,
    });
  }

  const nextPorts = new Set(tcpRoutes.map((r) => r.remotePort));
  for (const port of [...connection.tcpRoutes.keys()]) {
    if (!nextPorts.has(port)) {
      tcpPortOwners.remove(port, connection);
      if (tcpPortOwners.count(port) === 0) {
        tcpListeners.get(port)?.close();
        tcpListeners.delete(port);
      }
      connection.tcpRoutes.delete(port);
    }
  }
  for (const route of tcpRoutes) {
    if (connection.tcpRoutes.has(route.remotePort)) {
      connection.tcpRoutes.set(route.remotePort, {
        protocol: 'TCP',
        remotePort: route.remotePort,
        localTarget: route.localTarget,
      });
    } else {
      registerTcpRoute(connection, {
        protocol: 'TCP',
        remotePort: route.remotePort,
        localTarget: route.localTarget,
      });
    }
  }
}

setInterval(() => {
  // One fetch per tunnelId, applied to every replica connection sharing it
  // - all of a tunnel's connections serve the same route set, so refreshing
  // it once per tick per tunnel avoids redundant duplicate requests.
  for (const [tunnelId, conns] of connectionsByTunnel) {
    void (async () => {
      const routes = await fetchRoutesForTunnel(tunnelId);
      if (!routes) return;
      for (const connection of conns) applyRoutes(connection, routes);
    })();
  }
}, ROUTE_REFRESH_INTERVAL_MS).unref();

// Simple fixed-window per-IP rate limit on the public proxy path - not a
// substitute for a real WAF/CDN in front, but stops a single client from
// trivially hammering a tunnel. Swept periodically so it can't grow
// unbounded.
const rateLimitBuckets = new Map<string, { count: number; resetAt: number }>();
const RATE_LIMIT_WINDOW_MS = 60_000;

function clientIp(req: http.IncomingMessage): string {
  if (TRUST_PROXY) {
    const forwarded = req.headers['x-forwarded-for'];
    const first = Array.isArray(forwarded)
      ? forwarded[0]
      : forwarded?.split(',')[0];
    if (first?.trim()) return first.trim();
  }
  return req.socket.remoteAddress ?? 'unknown';
}

function isRateLimited(ip: string): boolean {
  const now = Date.now();
  const bucket = rateLimitBuckets.get(ip);
  if (!bucket || now > bucket.resetAt) {
    rateLimitBuckets.set(ip, { count: 1, resetAt: now + RATE_LIMIT_WINDOW_MS });
    return false;
  }
  bucket.count += 1;
  return bucket.count > RATE_LIMIT_PER_MINUTE;
}

setInterval(() => {
  const now = Date.now();
  for (const [ip, bucket] of rateLimitBuckets) {
    if (now > bucket.resetAt) rateLimitBuckets.delete(ip);
  }
}, RATE_LIMIT_WINDOW_MS).unref();

async function readBody(req: http.IncomingMessage): Promise<Buffer> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.length;
    if (total > MAX_BODY_BYTES) {
      throw new Error('Request body too large');
    }
    chunks.push(chunk as Buffer);
  }
  return Buffer.concat(chunks);
}

function headersToPlainObject(
  headers: http.IncomingHttpHeaders,
): Record<string, string> {
  const result: Record<string, string> = {};
  for (const [key, value] of Object.entries(headers)) {
    if (value === undefined) continue;
    result[key] = Array.isArray(value) ? value.join(', ') : value;
  }
  return result;
}

function sendError(res: http.ServerResponse, status: number, message: string) {
  res.writeHead(status, {
    'content-type': 'text/plain',
    'x-content-type-options': 'nosniff',
  });
  res.end(message);
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

/**
 * Cloudflare-style status page for the customer-facing proxy path (unknown
 * host / tunnel-client not connected / origin didn't respond) - makes clear
 * to the *visitor* which hop actually failed, since from their side a plain
 * 502/504 reads as "the whole site is down" when it's usually just the
 * machine behind the tunnel, not Eversit's own infrastructure. `steps`
 * mirrors Cloudflare's "You -> Cloudflare -> origin" diagram; omit it for
 * failures that aren't really a origin/tunnel-client problem (unknown
 * host - there's no tunnel to diagnose here at all).
 */
function renderStatusPage(opts: {
  status: number;
  title: string;
  description: string;
  requestId: string;
  steps?: { label: string; ok: boolean }[];
  detail?: string;
}): string {
  const steps = opts.steps;
  const stepsHtml = steps
    ? `<div class="steps">${steps
        .map(
          (step, i) => `
        ${i > 0 ? `<div class="line${steps[i - 1].ok && step.ok ? ' ok' : ''}"></div>` : ''}
        <div class="step ${step.ok ? 'ok' : 'bad'}">
          <div class="dot">${step.ok ? '&#10003;' : '&#10005;'}</div>
          <div class="label">${escapeHtml(step.label)}</div>
        </div>`,
        )
        .join('')}</div>`
    : '';
  const detailHtml = opts.detail
    ? `<div class="detail">${escapeHtml(opts.detail)}</div>`
    : '';

  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtml(opts.title)} - Eversit Tunnel</title>
<style>
  :root {
    color-scheme: light dark;
    --accent: oklch(62.04% .195 253.83);
    --bg: #ffffff;
    --fg: #0a0a0a;
    --muted: #6b7280;
    --border: #e5e7eb;
    --ok: #16a34a;
    --bad: #dc2626;
  }
  @media (prefers-color-scheme: dark) {
    :root { --bg: #0a0a0a; --fg: #fafafa; --muted: #9ca3af; --border: #27272a; }
  }
  * { box-sizing: border-box; }
  body {
    margin: 0;
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: var(--bg);
    color: var(--fg);
    font-family: ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  }
  .wrap { max-width: 560px; width: 100%; text-align: center; }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-weight: 700;
    font-size: 13px;
    letter-spacing: .08em;
    color: var(--accent);
    margin-bottom: 40px;
    text-transform: uppercase;
  }
  .eyebrow {
    font-size: 13px;
    font-weight: 600;
    letter-spacing: .05em;
    text-transform: uppercase;
    color: var(--muted);
    margin-bottom: 8px;
  }
  h1 { font-size: 26px; font-weight: 700; margin: 0 0 12px; line-height: 1.3; }
  p.desc { color: var(--muted); font-size: 15px; line-height: 1.6; margin: 0 0 36px; }
  .steps { display: flex; align-items: flex-start; justify-content: center; margin-bottom: 32px; }
  .step { display: flex; flex-direction: column; align-items: center; gap: 8px; width: 96px; }
  .step .dot {
    width: 36px; height: 36px; border-radius: 9999px;
    display: flex; align-items: center; justify-content: center;
    border: 2px solid var(--border);
    font-size: 15px;
  }
  .step.ok .dot { border-color: var(--ok); color: var(--ok); }
  .step.bad .dot {
    border-color: var(--bad);
    color: var(--bad);
    background: color-mix(in oklab, var(--bad) 12%, transparent);
  }
  .step .label { font-size: 12px; color: var(--muted); font-weight: 500; }
  .line { flex: 1 1 auto; height: 2px; background: var(--border); margin-top: 17px; }
  .line.ok { background: var(--ok); }
  .detail {
    text-align: left;
    background: color-mix(in oklab, var(--fg) 4%, transparent);
    border: 1px solid var(--border);
    border-radius: 16px;
    padding: 14px 18px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    color: var(--muted);
    word-break: break-word;
    margin-bottom: 32px;
  }
  footer { font-size: 12px; color: var(--muted); }
  footer a { color: var(--accent); text-decoration: none; }
</style>
</head>
<body>
  <div class="wrap">
    <div class="brand">Eversit Tunnel</div>
    <div class="eyebrow">Error ${opts.status}</div>
    <h1>${escapeHtml(opts.title)}</h1>
    <p class="desc">${escapeHtml(opts.description)}</p>
    ${stepsHtml}
    ${detailHtml}
    <footer>Request ID: ${escapeHtml(opts.requestId)} &middot; <a href="https://eversit.de">eversit.de</a></footer>
  </div>
</body>
</html>`;
}

function sendStatusPage(
  res: http.ServerResponse,
  opts: Parameters<typeof renderStatusPage>[0],
) {
  res.writeHead(opts.status, {
    'content-type': 'text/html; charset=utf-8',
    'x-content-type-options': 'nosniff',
  });
  res.end(renderStatusPage(opts));
}

function send(connection: ClientConnection, message: TunnelMessage) {
  if (connection.socket.readyState !== WebSocket.OPEN) return;
  connection.socket.send(
    JSON.stringify(encryptMessage(connection.key, message)),
  );
}

/**
 * cloudflared-style path-based ingress rules: the first rule (sorted by
 * priority, then by longest pathPrefix within the same priority) whose
 * pathPrefix the request path starts with wins; falls back to the route's
 * own localTarget when nothing matches or no rules exist - fully backward
 * compatible with a route that has none.
 */
function resolveLocalTarget(route: HttpTunnelRoute, path: string): string {
  if (route.ingressRules.length === 0) return route.localTarget;

  const sorted = [...route.ingressRules].sort(
    (a, b) =>
      a.priority - b.priority || b.pathPrefix.length - a.pathPrefix.length,
  );
  const match = sorted.find((rule) => path.startsWith(rule.pathPrefix));
  return match?.localTarget ?? route.localTarget;
}

async function handleBootstrapRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
) {
  if (req.method !== 'POST') {
    sendError(res, 405, 'Method not allowed');
    return;
  }

  let token: string | undefined;
  try {
    const body = await readBody(req);
    token = (JSON.parse(body.toString('utf8')) as { token?: string }).token;
  } catch {
    sendError(res, 400, 'Invalid request body');
    return;
  }
  if (!token) {
    sendError(res, 400, 'token is required');
    return;
  }

  const result = await bootstrapConnection(token);
  if (!result.valid) {
    sendError(res, 403, 'Invalid token');
    return;
  }

  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(
    JSON.stringify({
      serverUrl: result.serverUrl,
      clientCert: result.clientCert,
      clientKey: result.clientKey,
      caCert: result.caCert,
    }),
  );
}

async function handleHttpRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
) {
  if (isRateLimited(clientIp(req))) {
    sendError(res, 429, 'Too many requests');
    return;
  }

  const hostname = hostnameFromHost(req.headers.host);
  if (!hostname) {
    sendStatusPage(res, {
      status: 404,
      title: 'No tunnel configured for this address',
      description:
        "This hostname isn't set up as an Eversit Tunnel route. Double-check the domain in your dashboard, or that DNS has finished propagating.",
      requestId: crypto.randomUUID(),
    });
    return;
  }

  // Reserved path on this server's own public hostname - not a customer
  // route, so it's checked before the route lookup below (a customer's
  // hostname would never match PUBLIC_HOSTNAME, and their own /bootstrap
  // path, if any, lives under their own hostname instead).
  if (
    PUBLIC_HOSTNAME &&
    hostname === PUBLIC_HOSTNAME &&
    (req.url ?? '/') === '/bootstrap'
  ) {
    await handleBootstrapRequest(req, res);
    return;
  }

  const connection = connections.pick(hostname);
  const route = connection?.routes.get(hostname);
  if (!connection || !route) {
    sendStatusPage(res, {
      status: 502,
      title: 'Tunnel client is not connected',
      description:
        'Eversit Tunnel is routing correctly, but no tunnel-client is currently online for this address. The operator needs to start (or reconnect) their tunnel-client.',
      requestId: crypto.randomUUID(),
      steps: [
        { label: 'You', ok: true },
        { label: 'Eversit Tunnel', ok: true },
        { label: 'Tunnel Client', ok: false },
      ],
    });
    return;
  }

  let body: Buffer;
  try {
    body = await readBody(req);
  } catch {
    sendError(res, 413, 'Request body too large');
    return;
  }
  bumpBytes(connection.tunnelId, body.length);

  const path = req.url ?? '/';
  const method = req.method ?? 'GET';
  const startedAt = Date.now();
  const id = crypto.randomUUID();
  const message: TunnelRequestMessage = {
    type: 'request',
    id,
    method,
    path,
    headers: headersToPlainObject(req.headers),
    bodyBase64: body.length > 0 ? body.toString('base64') : null,
    localTarget: resolveLocalTarget(route, path),
    settings: route.settings,
  };

  const responsePromise = new Promise<{
    status: number;
    headers: Record<string, string>;
    bodyBase64: string | null;
  }>((resolve, reject) => {
    const timeout = setTimeout(() => {
      connection.pending.delete(id);
      reject(new Error('Tunnel client timed out'));
    }, REQUEST_TIMEOUT_MS);
    connection.pending.set(id, { resolve, reject, timeout });
  });

  send(connection, message);

  try {
    const response = await responsePromise;
    const responseBody = response.bodyBase64
      ? Buffer.from(response.bodyBase64, 'base64')
      : undefined;
    res.writeHead(response.status, response.headers);
    res.end(responseBody);
    bumpBytes(connection.tunnelId, responseBody?.length ?? 0);
    bumpMetric(connection.tunnelId, 'requestsTotal');
    appendLog(connection.tunnelId, {
      time: new Date().toISOString(),
      type: 'http',
      method,
      path,
      status: response.status,
      durationMs: Date.now() - startedAt,
    });
  } catch (err) {
    sendStatusPage(res, {
      status: 504,
      title: 'The server behind this tunnel did not respond',
      description:
        "Eversit Tunnel delivered your request to the tunnel-client, but the local server it forwards to didn't answer in time (or refused the connection). This is almost always an issue with that origin server, not with Eversit Tunnel.",
      requestId: id,
      steps: [
        { label: 'You', ok: true },
        { label: 'Eversit Tunnel', ok: true },
        { label: 'Origin Server', ok: false },
      ],
      detail: err instanceof Error ? err.message : 'Tunnel error',
    });
    bumpMetric(connection.tunnelId, 'errorsTotal');
    appendLog(connection.tunnelId, {
      time: new Date().toISOString(),
      type: 'http',
      method,
      path,
      status: 504,
      durationMs: Date.now() - startedAt,
    });
  }
}

const server = http.createServer((req, res) => {
  handleHttpRequest(req, res).catch(() => {
    if (!res.headersSent) {
      res.writeHead(500);
    }
    res.end();
  });
});

// One listener per port, shared across every HA replica currently serving
// it - NOT one per connection. Several tunnel-client replicas registering
// the same TCP route all add themselves to tcpPortOwners (see
// RoundRobinRegistry) around this single bound socket; binding a second
// listener on the same port would just fail with EADDRINUSE.
const tcpListeners = new Map<number, net.Server>();

/** Binds the shared public listener for a port the first time any connection registers it. */
function ensureTcpListener(remotePort: number) {
  if (tcpListeners.has(remotePort)) return;

  const listener = net.createServer((socket) => {
    const connection = tcpPortOwners.pick(remotePort);
    const route = connection?.tcpRoutes.get(remotePort);
    if (!connection || !route) {
      socket.destroy();
      return;
    }

    const id = crypto.randomUUID();
    const openedAt = Date.now();
    connection.tcpSockets.set(id, socket);
    send(connection, {
      type: 'tcp-open',
      id,
      remotePort,
      localTarget: route.localTarget,
    });
    bumpMetric(connection.tunnelId, 'requestsTotal');
    appendLog(connection.tunnelId, {
      time: new Date().toISOString(),
      type: 'tcp-open',
      remotePort,
    });

    socket.on('data', (data: Buffer) => {
      bumpBytes(connection.tunnelId, data.length);
      send(connection, {
        type: 'tcp-data',
        id,
        dataBase64: data.toString('base64'),
      });
    });
    const cleanup = () => {
      if (connection.tcpSockets.get(id) !== socket) return;
      connection.tcpSockets.delete(id);
      send(connection, { type: 'tcp-close', id });
      appendLog(connection.tunnelId, {
        time: new Date().toISOString(),
        type: 'tcp-close',
        remotePort,
        durationMs: Date.now() - openedAt,
      });
    };
    socket.on('end', cleanup);
    socket.on('close', cleanup);
    socket.on('error', () => {
      bumpMetric(connection.tunnelId, 'errorsTotal');
      cleanup();
    });
  });

  listener.on('error', (err) => {
    console.error(
      `[tunnel-server] TCP listener error on port ${remotePort}: ${err.message}`,
    );
  });
  listener.listen(remotePort, '::');
  tcpListeners.set(remotePort, listener);
}

function registerTcpRoute(connection: ClientConnection, route: TcpTunnelRoute) {
  connection.tcpRoutes.set(route.remotePort, route);
  tcpPortOwners.add(route.remotePort, connection);
  ensureTcpListener(route.remotePort);
}

/** Tears down this connection's own open streams and its membership in any shared TCP listeners, closing a listener once its last replica leaves. */
function closeTcpRoutes(connection: ClientConnection) {
  for (const port of connection.tcpRoutes.keys()) {
    tcpPortOwners.remove(port, connection);
    if (tcpPortOwners.count(port) === 0) {
      tcpListeners.get(port)?.close();
      tcpListeners.delete(port);
    }
  }
  for (const socket of connection.tcpSockets.values()) {
    socket.destroy();
  }
  connection.tcpRoutes.clear();
  connection.tcpSockets.clear();
}

async function handleRegistration(
  socket: WebSocket,
  req: http.IncomingMessage,
) {
  const authHeader = req.headers['authorization'];
  const token =
    typeof authHeader === 'string'
      ? authHeader.replace(/^Bearer\s+/i, '')
      : null;

  if (!token) {
    socket.close(4001, 'Missing token');
    return;
  }

  const result = await validateToken(token);
  if (!result.valid || !result.routes || !result.tunnelId) {
    socket.close(4003, 'Invalid token');
    return;
  }
  const tunnelId = result.tunnelId;

  // Derived once per connection from the plaintext token presented above
  // (needed anyway to validate against the stored hash) - never persisted,
  // just held for this connection's lifetime. See tunnel-protocol's
  // deriveTunnelKey doc comment for why this needs no separate
  // provisioning step.
  const key = deriveTunnelKey(token);

  const httpRoutes = result.routes.filter(
    (
      route,
    ): route is ValidateTokenRoute & { protocol: 'HTTP'; hostname: string } =>
      route.protocol === 'HTTP' && !!route.hostname,
  );
  const tcpRoutes = result.routes.filter(
    (
      route,
    ): route is ValidateTokenRoute & { protocol: 'TCP'; remotePort: number } =>
      route.protocol === 'TCP' && route.remotePort != null,
  );

  const routes = new Map<string, HttpTunnelRoute>(
    httpRoutes.map((route) => [
      route.hostname,
      {
        protocol: 'HTTP',
        hostname: route.hostname,
        localTarget: route.localTarget,
        ingressRules: route.ingressRules,
        settings: route.settings,
      },
    ]),
  );

  const connection: ClientConnection = {
    socket,
    tunnelId,
    key,
    replica: {
      id: firstHeader(req, 'x-replica-id') ?? crypto.randomUUID(),
      hostname: firstHeader(req, 'x-replica-hostname') ?? '-',
      platform: firstHeader(req, 'x-replica-platform') ?? '-',
      arch: firstHeader(req, 'x-replica-arch') ?? '-',
      // Use clientIp(), not req.socket.remoteAddress directly - behind a
      // proxy/LB (TRUST_PROXY=true) the raw socket only ever sees that
      // proxy's own address (e.g. a cluster-internal CNI gateway IP like
      // 10.42.x.x), not the tunnel-client's real origin.
      originIp: clientIp(req).replace(/^::ffff:/, ''),
      connectedAt: new Date().toISOString(),
    },
    routes,
    pending: new Map(),
    tcpRoutes: new Map(),
    tcpSockets: new Map(),
  };

  // HA: several tunnel-client replicas can share one hostname/port at once
  // - each is added alongside whichever others are already connected
  // rather than evicting them. See RoundRobinRegistry.
  for (const hostname of routes.keys()) {
    connections.add(hostname, connection);
  }
  for (const route of tcpRoutes) {
    registerTcpRoute(connection, {
      protocol: 'TCP',
      remotePort: route.remotePort,
      localTarget: route.localTarget,
    });
  }

  const byTunnel =
    connectionsByTunnel.get(tunnelId) ?? new Set<ClientConnection>();
  byTunnel.add(connection);
  connectionsByTunnel.set(tunnelId, byTunnel);
  // Don't wait for the next periodic tick - a newly-connected replica
  // should show up on the dashboard right away.
  void pushMetrics(tunnelId);

  console.log(
    `[tunnel-server] client connected (tunnel ${tunnelId}): ${[...routes.keys(), ...tcpRoutes.map((r) => `:${r.remotePort}`)].join(', ') || '(no routes)'}`,
  );

  socket.on('message', (raw) => {
    let parsed: TunnelMessage;
    try {
      const envelope = JSON.parse(raw.toString());
      if (envelope?.type !== 'enc') return;
      parsed = decryptMessage(connection.key, envelope);
    } catch {
      return;
    }

    if (parsed.type === 'response') {
      const pending = connection.pending.get(parsed.id);
      if (!pending) return;
      clearTimeout(pending.timeout);
      connection.pending.delete(parsed.id);
      pending.resolve({
        status: parsed.status,
        headers: parsed.headers,
        bodyBase64: parsed.bodyBase64,
      });
    } else if (parsed.type === 'error') {
      const pending = connection.pending.get(parsed.id);
      if (pending) {
        clearTimeout(pending.timeout);
        connection.pending.delete(parsed.id);
        pending.reject(new Error(parsed.message));
        return;
      }
      // Not an HTTP request - could be a rejected tcp-open (no matching
      // public socket to react to; the client-side tunnel-client is the
      // one that decides not to open one, this is purely informational).
    } else if (parsed.type === 'tcp-data') {
      // Bytes produced by the local service, to be written to the
      // matching public-facing socket.
      const publicSocket = connection.tcpSockets.get(parsed.id);
      const outBuf = Buffer.from(parsed.dataBase64, 'base64');
      bumpBytes(connection.tunnelId, outBuf.length);
      publicSocket?.write(outBuf);
    } else if (parsed.type === 'tcp-close') {
      const publicSocket = connection.tcpSockets.get(parsed.id);
      if (publicSocket) {
        connection.tcpSockets.delete(parsed.id);
        publicSocket.end();
      }
    }
  });

  socket.on('close', () => {
    for (const hostname of connection.routes.keys()) {
      connections.remove(hostname, connection);
    }
    closeTcpRoutes(connection);
    connectionsByTunnel.get(tunnelId)?.delete(connection);
    const wasLastReplica = connectionsByTunnel.get(tunnelId)?.size === 0;
    if (wasLastReplica) {
      connectionsByTunnel.delete(tunnelId);
      // The periodic push loop only iterates tunnels still in
      // connectionsByTunnel, so once the last replica leaves it would never
      // push again - the backend's connectedReplicas would stay stuck at
      // whatever it last saw. Push one final 0 immediately instead of
      // leaving that stale.
      void pushMetrics(tunnelId);
    }
    for (const pending of connection.pending.values()) {
      clearTimeout(pending.timeout);
      pending.reject(new Error('Tunnel client disconnected'));
    }
    console.log(
      `[tunnel-server] client disconnected (tunnel ${tunnelId}): ${[...connection.routes.keys()].join(', ') || '(no routes)'}`,
    );
  });
}

// "::" is the IPv6 wildcard address - on Linux/most cloud hosts (unless
// net.ipv6.bindv6only is set) this also accepts IPv4 connections
// (IPv4-mapped addresses), giving dual-stack support from one listener.
server.listen(PORT, '::', () => {
  console.log(
    `[tunnel-server] listening on [::]:${PORT} (dual-stack, plain HTTP - expects Caddy/a TLS proxy in front)`,
  );
});

function handleInternalRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
) {
  if (req.method === 'GET' && req.url?.startsWith('/internal/ask-tls')) {
    const url = new URL(req.url, 'http://internal');
    checkHostnameExists(url.searchParams.get('domain') ?? '').then((exists) => {
      res.writeHead(exists ? 200 : 404);
      res.end();
    });
    return;
  }
  res.writeHead(404);
  res.end();
}

// Bound to loopback only - this must never be reachable from the public
// internet, see INTERNAL_PORT. Caddy is expected to run as a sidecar on the
// same host and call this over 127.0.0.1.
http
  .createServer(handleInternalRequest)
  .listen(INTERNAL_PORT, '127.0.0.1', () => {
    console.log(
      `[tunnel-server] internal ask-tls endpoint on 127.0.0.1:${INTERNAL_PORT}`,
    );
  });

// ─── Control-plane mTLS listener ───────────────────────────────────────
//
// A dedicated TLS-terminating listener (NOT behind Caddy) carrying only the
// /register WebSocket - separate from the plain-HTTP public proxy above so
// mutual-TLS enforcement lives in this process itself and can't be lost to
// a reverse-proxy misconfiguration. Node refuses any connection whose
// client certificate doesn't chain to TUNNEL_CA_CERT before the WS upgrade
// even runs (rejectUnauthorized+ca), so no manual verification code is
// needed here. See scripts/tunnel-ca-setup.js for how the three PEM values
// below are generated, and TunnelCertService for how each tunnel's client
// certificate is issued.
function decodeEnvPem(name: string): string {
  const value = process.env[name];
  if (!value) {
    throw new Error(
      `${name} is required (base64-encoded PEM - see scripts/tunnel-ca-setup.js).`,
    );
  }
  return Buffer.from(value, 'base64').toString('utf8');
}

const controlServer = https.createServer(
  {
    cert: decodeEnvPem('TUNNEL_CONTROL_TLS_CERT'),
    key: decodeEnvPem('TUNNEL_CONTROL_TLS_KEY'),
    ca: decodeEnvPem('TUNNEL_CA_CERT'),
    requestCert: true,
    rejectUnauthorized: true,
  },
  (req, res) => {
    res.writeHead(404);
    res.end();
  },
);

const wss = new WebSocketServer({ server: controlServer, path: '/register' });
wss.on('connection', (socket, req) => {
  (socket as WebSocket & { isAlive?: boolean }).isAlive = true;
  socket.on('pong', function pong(this: WebSocket & { isAlive?: boolean }) {
    this.isAlive = true;
  });
  handleRegistration(socket, req).catch((err) => {
    console.error(`[tunnel-server] registration error: ${err}`);
    socket.close(1011, 'Internal error');
  });
});

// A tunnel-client can disappear without a close frame ever arriving - its
// network can drop, or a NAT mapping upstream can silently expire - leaving
// this socket (and everything registered against it: routes, pending
// requests, TCP sockets) stuck open forever from the server's point of
// view. Ping every connected client and terminate any that didn't
// pong since the last sweep, so socket.on('close') above still fires and
// tears the stale registration down.
const HEARTBEAT_INTERVAL_MS = 30_000;
const heartbeatInterval = setInterval(() => {
  for (const socket of wss.clients) {
    const tracked = socket as WebSocket & { isAlive?: boolean };
    if (tracked.isAlive === false) {
      socket.terminate();
      continue;
    }
    tracked.isAlive = false;
    socket.ping();
  }
}, HEARTBEAT_INTERVAL_MS);
wss.on('close', () => clearInterval(heartbeatInterval));

controlServer.listen(CONTROL_TLS_PORT, '::', () => {
  console.log(
    `[tunnel-server] control-plane mTLS listener on [::]:${CONTROL_TLS_PORT}`,
  );
});
