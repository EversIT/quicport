import * as http from 'http';
import * as http2 from 'http2';
import * as net from 'net';
import * as tls from 'tls';
import * as os from 'os';
import * as crypto from 'crypto';
import { URL } from 'url';
import { WebSocket } from 'ws';
import {
  decryptMessage,
  deriveTunnelKey,
  encryptMessage,
  MAX_BODY_BYTES,
  TunnelErrorMessage,
  TunnelMessage,
  TunnelRequestMessage,
  TunnelResponseMessage,
  TunnelRouteSettings,
} from '@eversit/tunnel-protocol';

// No explicit timeout was ever set on the outbound request before settings
// existed - a local target that accepts the TCP connection but never
// responds could hang a request until REQUEST_TIMEOUT_MS on the
// tunnel-server side gave up. Give it a sane default instead of "none".
const DEFAULT_CONNECT_TIMEOUT_MS = 10_000;
const DEFAULT_KEEP_ALIVE_MSECS = 1_000;
const DEFAULT_MAX_SOCKETS = 32;

// Reads `--flag value` from argv - lets `docker run eversit/eversitd
// --token xxx` work (Docker appends any trailing args to the image's CMD),
// not just `-e TUNNEL_TOKEN=xxx`.
function argValue(flag: string): string | undefined {
  const index = process.argv.indexOf(flag);
  return index !== -1 ? process.argv[index + 1] : undefined;
}

// Structured logging in cloudflared's own style (timestamp, level,
// message, key=value fields) rather than a bare "[tunnel-client] ..."
// prefix - this process's stdout ends up in the same log viewers customers
// already know from cloudflared, so it should read the same way there.
type LogLevel = 'INF' | 'WRN' | 'ERR';

function log(
  level: LogLevel,
  message: string,
  fields: Record<string, string | number> = {},
) {
  const timestamp = new Date().toISOString().replace(/\.\d{3}Z$/, 'Z');
  const fieldsStr = Object.entries(fields)
    .map(([key, value]) => `${key}=${value}`)
    .join(' ');
  console.log(
    `${timestamp} ${level} ${message}${fieldsStr ? ` ${fieldsStr}` : ''}`,
  );
}

// Connection token issued by the dashboard when creating the tunnel (see
// TunnelsService#createTunnel) - identifies this connection, not any single
// route. Which hostnames/ports it serves and where each forwards to is
// entirely server-side config (see TunnelsService#addRoute, managed
// through the dashboard) - this process just proxies whatever request or
// TCP stream arrives, to whichever localTarget it's tagged with.
const TOKEN = argValue('--token') ?? process.env['TUNNEL_TOKEN'];

if (!TOKEN) {
  log(
    'ERR',
    'A connection token is required: --token xxx, or TUNNEL_TOKEN (get it from the dashboard when creating a tunnel).',
  );
  process.exit(1);
}

// tunnel-server's public bootstrap endpoint (see that process's own
// "Bootstrap" README section) - deliberately not exposed as an env var or
// CLI flag, and never logged (not even on failure): a customer has no
// legitimate reason to point this at anything else, since tunnel-server is
// infrastructure we operate, not something they run themselves. The token
// alone is the only input this process accepts.
const BOOTSTRAP_URL = 'https://tunnel.eversit.de/bootstrap';

interface ConnectionInfo {
  serverUrl: string;
  clientCert: string;
  clientKey: string;
  caCert: string;
}

/**
 * The token is the only credential this process ever takes from the
 * outside - everything else it needs to connect (server address, mTLS
 * client certificate/key, CA) is fetched from BOOTSTRAP_URL, which mints a
 * fresh client certificate for this tunnel on every call (see
 * TunnelCertService - the original cert/key were never persisted
 * server-side, so there's nothing else to hand back). There is no way to
 * supply cert/key/CA/server URL directly instead - that surface was
 * removed deliberately so a container can be started with nothing but a
 * token, and so nothing sensitive beyond the token itself has to be
 * generated, copied, or stored outside this process.
 */
async function resolveConnectionInfo(token: string): Promise<ConnectionInfo> {
  let response: Response;
  try {
    response = await fetch(BOOTSTRAP_URL, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ token }),
    });
  } catch {
    log(
      'ERR',
      'failed to reach the tunnel service - check network connectivity and try again.',
    );
    process.exit(1);
  }
  if (!response.ok) {
    log(
      'ERR',
      `bootstrap failed: HTTP ${response.status} (check the token is correct and active)`,
    );
    process.exit(1);
  }
  const data = (await response.json()) as Partial<ConnectionInfo>;
  if (!data.serverUrl || !data.clientCert || !data.clientKey || !data.caCert) {
    log('ERR', 'bootstrap response was missing required fields');
    process.exit(1);
  }
  // clientCert/clientKey/caCert arrive as plain PEM text, not base64 - see
  // the tunnel-server /bootstrap handler, which JSON.stringifies them
  // straight through from tunnels-service's TunnelCertService without any
  // encoding step. decodePem() is only for the TLS_CA_PEM *settings* value
  // below (admin-entered base64 in the dashboard) - applying it here too
  // used to base64-decode already-plain PEM, corrupting it and making
  // every connection fail with "PEM routines::no start line".
  return {
    serverUrl: data.serverUrl,
    clientCert: data.clientCert,
    clientKey: data.clientKey,
    caCert: data.caCert,
  };
}

// Identifies this specific replica in the dashboard's Overview tab (see
// apps/tunnel-server's ClientConnection) - regenerated every process
// start, deliberately not persisted anywhere: a "replica" is this running
// instance, not a stable identity across restarts.
const REPLICA_ID = crypto.randomUUID();

// Every message on the wire is additionally encrypted with a key derived
// from TOKEN (see tunnel-protocol's deriveTunnelKey) - application-layer
// defense in depth on top of the mTLS transport above, so tunnel content
// stays opaque even if that transport were ever misconfigured or inspected
// at some intermediate hop.
const tunnelKey = deriveTunnelKey(TOKEN);

// This process never binds or listens on any port - it only ever makes
// outbound connections: out to the tunnel-server's WebSocket, and out to
// its own local targets below. No inbound port needs to be opened on
// whatever network it runs on.

function headersForLocalRequest(
  headers: Record<string, string>,
  targetHost: string,
  hostHeaderOverride: string | undefined,
): http.OutgoingHttpHeaders {
  const result: http.OutgoingHttpHeaders = {};
  for (const [key, value] of Object.entries(headers)) {
    // The tunnel's public Host header would confuse the local service
    // (virtual-host routing, absolute-URL generation, etc.) - replace it
    // with the local target's own host, or the route's configured override.
    if (key.toLowerCase() === 'host') continue;
    result[key] = value;
  }
  result['host'] = hostHeaderOverride || targetHost;
  return result;
}

function decodePem(base64Pem: string | undefined): string | undefined {
  return base64Pem
    ? Buffer.from(base64Pem, 'base64').toString('utf8')
    : undefined;
}

// Only applies when tlsMatchSniToHost is set - the effective Host header a
// request carries (override if configured, else the target's own host),
// with any :port stripped since SNI is a hostname, not a hostname:port.
function effectiveSniHost(
  localTargetHost: string,
  settings: TunnelRouteSettings,
): string | undefined {
  if (!settings.tlsMatchSniToHost) return settings.tlsServerName || undefined;
  return (settings.hostHeader || localTargetHost).replace(/:\d+$/, '');
}

interface ConnectionSettings {
  isHttps: boolean;
  connectTimeoutMs: number;
  tlsTimeoutMs?: number;
  tlsSkipVerify?: boolean;
  servername?: string;
  ca?: string;
  keepAliveMsecs: number;
}

/**
 * A custom `net.connect` + (for https) `tls.connect` pair, wired in as an
 * http.Agent's `createConnection` below - gives connectTimeoutMs and
 * tlsTimeoutMs genuinely separate meaning (TCP connect vs TLS handshake)
 * instead of one blanket "give up after N ms" the way a plain request-level
 * `timeout` option would. The resulting socket (TLS-wrapped or not) is
 * handed back to the http layer either way, which doesn't need to know or
 * care that TLS happened below it - the same trick https.Agent itself uses
 * internally.
 */
function createTimedConnection(
  target: { host: string; port: number },
  settings: ConnectionSettings,
  callback: (err: Error | null, socket?: net.Socket) => void,
) {
  const socket = net.connect({ host: target.host, port: target.port });
  let settled = false;

  const connectTimer = setTimeout(() => {
    if (settled) return;
    settled = true;
    socket.destroy(
      new Error(`Connect timed out after ${settings.connectTimeoutMs}ms`),
    );
  }, settings.connectTimeoutMs);

  socket.once('error', (err) => {
    if (settled) return;
    settled = true;
    clearTimeout(connectTimer);
    callback(err);
  });

  socket.once('connect', () => {
    clearTimeout(connectTimer);
    socket.setKeepAlive(true, settings.keepAliveMsecs);

    if (!settings.isHttps) {
      settled = true;
      callback(null, socket);
      return;
    }

    const tlsSocket = tls.connect({
      socket,
      servername: settings.servername,
      ca: settings.ca,
      rejectUnauthorized: !settings.tlsSkipVerify,
    });

    const tlsTimer = settings.tlsTimeoutMs
      ? setTimeout(() => {
          if (settled) return;
          settled = true;
          tlsSocket.destroy(
            new Error(
              `TLS handshake timed out after ${settings.tlsTimeoutMs}ms`,
            ),
          );
        }, settings.tlsTimeoutMs)
      : null;

    tlsSocket.once('error', (err) => {
      if (settled) return;
      settled = true;
      if (tlsTimer) clearTimeout(tlsTimer);
      callback(err);
    });
    tlsSocket.once('secureConnect', () => {
      if (settled) return;
      settled = true;
      if (tlsTimer) clearTimeout(tlsTimer);
      callback(null, tlsSocket);
    });
  });
}

// One http.Agent per distinct (target, settings) combination, reused across
// requests so keepAlive/keepAliveConnections/tcpKeepAliveInterval actually
// have connections to pool instead of creating a fresh one every time.
// Never evicted - the number of distinct routes x settings a single
// tunnel-client process serves is small and stable, not worth the
// complexity of a TTL/LRU for this.
const agentCache = new Map<string, http.Agent>();

function agentCacheKey(
  hostname: string,
  port: number,
  isHttps: boolean,
  settings: TunnelRouteSettings,
): string {
  return JSON.stringify([
    hostname,
    port,
    isHttps,
    settings.hostHeader ?? '',
    settings.tlsSkipVerify ?? false,
    settings.tlsServerName ?? '',
    settings.tlsMatchSniToHost ?? false,
    settings.tlsCaPem ?? '',
    settings.connectTimeoutMs ?? DEFAULT_CONNECT_TIMEOUT_MS,
    settings.tlsTimeoutMs ?? 0,
    settings.keepAliveTimeoutMs ?? 0,
    settings.keepAliveConnections ?? DEFAULT_MAX_SOCKETS,
    settings.tcpKeepAliveIntervalMs ?? DEFAULT_KEEP_ALIVE_MSECS,
  ]);
}

function getAgentFor(
  hostname: string,
  port: number,
  isHttps: boolean,
  settings: TunnelRouteSettings,
): http.Agent {
  const key = agentCacheKey(hostname, port, isHttps, settings);
  const cached = agentCache.get(key);
  if (cached) return cached;

  const connectionSettings: ConnectionSettings = {
    isHttps,
    connectTimeoutMs: settings.connectTimeoutMs ?? DEFAULT_CONNECT_TIMEOUT_MS,
    tlsTimeoutMs: settings.tlsTimeoutMs,
    tlsSkipVerify: settings.tlsSkipVerify,
    servername: effectiveSniHost(`${hostname}:${port}`, settings),
    ca: decodePem(settings.tlsCaPem),
    keepAliveMsecs: settings.tcpKeepAliveIntervalMs ?? DEFAULT_KEEP_ALIVE_MSECS,
  };
  const maxSockets = settings.keepAliveConnections ?? DEFAULT_MAX_SOCKETS;

  const agent = new http.Agent({
    keepAlive: true,
    keepAliveMsecs: connectionSettings.keepAliveMsecs,
    maxSockets,
    maxFreeSockets: maxSockets,
    ...(settings.keepAliveTimeoutMs
      ? { timeout: settings.keepAliveTimeoutMs }
      : {}),
  });
  // Node's Agent type doesn't declare the async (err, socket) callback form
  // in its TS signature, but it's the documented/supported way to hand back
  // a socket you built yourself (same shape https.Agent uses internally).
  (
    agent as unknown as {
      createConnection: (
        options: unknown,
        cb: (err: Error | null, socket?: net.Socket) => void,
      ) => void;
    }
  ).createConnection = (_options, cb) =>
    createTimedConnection({ host: hostname, port }, connectionSettings, cb);

  agentCache.set(key, agent);
  return agent;
}

// One HTTP/2 session per distinct (origin, settings) combination - HTTP/2
// multiplexes many requests over a single connection by design, so unlike
// the Agent above this is one shared session, not a pool. Dropped and
// recreated on error/close rather than reused once broken.
const http2SessionCache = new Map<string, http2.ClientHttp2Session>();

function getHttp2Session(
  origin: string,
  servername: string | undefined,
  ca: string | undefined,
  tlsSkipVerify: boolean | undefined,
): http2.ClientHttp2Session {
  const key = JSON.stringify([
    origin,
    servername ?? '',
    ca ?? '',
    tlsSkipVerify ?? false,
  ]);
  const existing = http2SessionCache.get(key);
  if (existing && !existing.closed && !existing.destroyed) return existing;

  const session = http2.connect(origin, {
    rejectUnauthorized: !tlsSkipVerify,
    servername,
    ca,
  });
  session.on('error', () => http2SessionCache.delete(key));
  session.on('close', () => http2SessionCache.delete(key));
  http2SessionCache.set(key, session);
  return session;
}

function forwardViaHttp2(
  message: TunnelRequestMessage,
  localTarget: URL,
  settings: TunnelRouteSettings,
): Promise<TunnelResponseMessage | TunnelErrorMessage> {
  return new Promise((resolve) => {
    const effectiveHost = settings.hostHeader || localTarget.host;
    const servername = effectiveSniHost(localTarget.host, settings);
    const ca = decodePem(settings.tlsCaPem);

    let session: http2.ClientHttp2Session;
    try {
      session = getHttp2Session(
        localTarget.origin,
        servername,
        ca,
        settings.tlsSkipVerify,
      );
    } catch (err) {
      resolve({
        type: 'error',
        id: message.id,
        message: `Local service unreachable: ${(err as Error).message}`,
      });
      return;
    }

    const headers: http2.OutgoingHttpHeaders = {
      ':method': message.method,
      ':path': message.path,
      ':authority': effectiveHost,
    };
    for (const [key, value] of Object.entries(message.headers)) {
      const lower = key.toLowerCase();
      // HTTP/2 forbids connection-specific header fields (RFC 7540 §8.1.2.2)
      // and requires pseudo-headers instead of Host - both are set above.
      if (lower === 'host' || lower === 'connection' || lower.startsWith(':'))
        continue;
      headers[key] = value;
    }

    let req: http2.ClientHttp2Stream;
    try {
      req = session.request(headers);
    } catch (err) {
      resolve({
        type: 'error',
        id: message.id,
        message: `Local service unreachable: ${(err as Error).message}`,
      });
      return;
    }

    const connectTimeoutMs =
      settings.connectTimeoutMs ?? DEFAULT_CONNECT_TIMEOUT_MS;
    req.setTimeout(connectTimeoutMs, () => {
      req.destroy(
        new Error(`Local target timed out after ${connectTimeoutMs}ms`),
      );
    });

    let status = 502;
    const responseHeaders: Record<string, string> = {};
    req.on('response', (headersReceived) => {
      status = Number(headersReceived[':status']) || 502;
      for (const [key, value] of Object.entries(headersReceived)) {
        if (key.startsWith(':') || value === undefined) continue;
        responseHeaders[key] = Array.isArray(value)
          ? value.join(', ')
          : String(value);
      }
    });

    const chunks: Buffer[] = [];
    let total = 0;
    let tooLarge = false;
    req.on('data', (chunk: Buffer) => {
      total += chunk.length;
      if (total > MAX_BODY_BYTES) {
        tooLarge = true;
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      if (tooLarge) {
        resolve({
          type: 'error',
          id: message.id,
          message: 'Local response body too large',
        });
        return;
      }
      const body = Buffer.concat(chunks);
      resolve({
        type: 'response',
        id: message.id,
        status,
        headers: responseHeaders,
        bodyBase64: body.length > 0 ? body.toString('base64') : null,
      });
    });
    req.on('error', (err) => {
      resolve({
        type: 'error',
        id: message.id,
        message: `Local service unreachable: ${err.message}`,
      });
    });

    if (message.bodyBase64) {
      req.end(Buffer.from(message.bodyBase64, 'base64'));
    } else {
      req.end();
    }
  });
}

function forwardToLocalTarget(
  message: TunnelRequestMessage,
): Promise<TunnelResponseMessage | TunnelErrorMessage> {
  let localTarget: URL;
  try {
    localTarget = new URL(message.localTarget);
  } catch {
    return Promise.resolve({
      type: 'error',
      id: message.id,
      message: `Invalid local target: ${message.localTarget}`,
    });
  }

  const settings: TunnelRouteSettings = message.settings ?? {};
  const isHttps = localTarget.protocol === 'https:';

  if (isHttps && settings.http2Origin) {
    return forwardViaHttp2(message, localTarget, settings);
  }

  return new Promise((resolve) => {
    const port = Number(localTarget.port) || (isHttps ? 443 : 80);
    const agent = getAgentFor(localTarget.hostname, port, isHttps, settings);

    const proxyReq = http.request(
      {
        hostname: localTarget.hostname,
        port,
        path: message.path,
        method: message.method,
        headers: headersForLocalRequest(
          message.headers,
          localTarget.host,
          settings.hostHeader,
        ),
        agent,
      },
      (proxyRes) => {
        const chunks: Buffer[] = [];
        let total = 0;
        let tooLarge = false;

        proxyRes.on('data', (chunk: Buffer) => {
          total += chunk.length;
          if (total > MAX_BODY_BYTES) {
            tooLarge = true;
            proxyRes.destroy();
            return;
          }
          chunks.push(chunk);
        });

        proxyRes.on('end', () => {
          if (tooLarge) {
            resolve({
              type: 'error',
              id: message.id,
              message: 'Local response body too large',
            });
            return;
          }
          const body = Buffer.concat(chunks);
          const headers: Record<string, string> = {};
          for (const [key, value] of Object.entries(proxyRes.headers)) {
            if (value === undefined) continue;
            headers[key] = Array.isArray(value) ? value.join(', ') : value;
          }
          resolve({
            type: 'response',
            id: message.id,
            status: proxyRes.statusCode ?? 502,
            headers,
            bodyBase64: body.length > 0 ? body.toString('base64') : null,
          });
        });
      },
    );

    proxyReq.on('error', (err) => {
      resolve({
        type: 'error',
        id: message.id,
        message: `Local service unreachable: ${err.message}`,
      });
    });

    if (message.bodyBase64) {
      proxyReq.end(Buffer.from(message.bodyBase64, 'base64'));
    } else {
      proxyReq.end();
    }
  });
}

// Local sockets for currently-open TCP streams, keyed by the stream id the
// tunnel-server assigned when it accepted the public connection.
const tcpSockets = new Map<string, net.Socket>();

function parseHostPort(target: string): { host: string; port: number } | null {
  const match = target.match(/^([^:]+):(\d{1,5})$/);
  if (!match) return null;
  const port = parseInt(match[2], 10);
  if (port < 1 || port > 65535) return null;
  return { host: match[1], port };
}

function handleTcpOpen(socket: WebSocket, id: string, localTarget: string) {
  const parsed = parseHostPort(localTarget);
  if (!parsed) {
    send(socket, { type: 'tcp-close', id });
    return;
  }

  const local = net.connect(parsed.port, parsed.host);
  tcpSockets.set(id, local);

  local.on('data', (data: Buffer) => {
    send(socket, { type: 'tcp-data', id, dataBase64: data.toString('base64') });
  });
  const cleanup = () => {
    if (tcpSockets.get(id) !== local) return;
    tcpSockets.delete(id);
    send(socket, { type: 'tcp-close', id });
  };
  local.on('end', cleanup);
  local.on('close', cleanup);
  local.on('error', cleanup);
}

function handleTcpData(id: string, dataBase64: string) {
  tcpSockets.get(id)?.write(Buffer.from(dataBase64, 'base64'));
}

function handleTcpClose(id: string) {
  const socket = tcpSockets.get(id);
  if (socket) {
    tcpSockets.delete(id);
    socket.end();
  }
}

function send(socket: WebSocket, message: TunnelMessage) {
  if (socket.readyState !== WebSocket.OPEN) return;
  socket.send(JSON.stringify(encryptMessage(tunnelKey, message)));
}

// The server can vanish without ever sending a close frame - e.g. the
// homelab's ISP hands out a new WAN IP overnight, which silently drops the
// NAT mapping the existing TCP connection relied on. No FIN/RST ever
// arrives, so without a heartbeat this socket would sit "connected" forever
// while actually being dead. Ping every HEARTBEAT_INTERVAL_MS and require a
// pong within HEARTBEAT_TIMEOUT_MS, or tear the socket down so the existing
// reconnect-on-close logic below kicks in.
const HEARTBEAT_INTERVAL_MS = 30_000;
const HEARTBEAT_TIMEOUT_MS = 10_000;

function connect(info: ConnectionInfo) {
  const url = `${info.serverUrl.replace(/\/$/, '')}/register`;
  // Regenerated per attempt, mirroring cloudflared's own "connection" field
  // - it identifies this specific socket, not the replica (that's
  // REPLICA_ID) or the tunnel.
  const connectionId = crypto.randomUUID();
  const serverHost = new URL(info.serverUrl).hostname;
  const socket = new WebSocket(url, {
    headers: {
      authorization: `Bearer ${TOKEN}`,
      // Self-reported, purely informational for the dashboard's replica
      // list - none of this is trusted for anything security-relevant
      // (that's what the token + mTLS cert above are for).
      'x-replica-id': REPLICA_ID,
      'x-replica-hostname': os.hostname(),
      'x-replica-platform': process.platform,
      'x-replica-arch': process.arch,
    },
    // mTLS: presents the client cert/key to tunnel-server, and verifies
    // tunnel-server's own certificate against caCert rather than the system
    // trust store - both ends are anchored at the one private CA from
    // scripts/tunnel-ca-setup.js, not a public CA.
    cert: info.clientCert,
    key: info.clientKey,
    ca: info.caCert,
  });

  let heartbeatTimer: NodeJS.Timeout | undefined;
  let pongTimer: NodeJS.Timeout | undefined;

  function scheduleHeartbeat() {
    heartbeatTimer = setTimeout(() => {
      if (socket.readyState !== WebSocket.OPEN) return;
      socket.ping();
      pongTimer = setTimeout(() => {
        log('WRN', 'failed to serve tunnel connection', {
          error: 'timeout: no recent network activity',
          connection: connectionId,
        });
        socket.terminate();
      }, HEARTBEAT_TIMEOUT_MS);
    }, HEARTBEAT_INTERVAL_MS);
  }

  function clearHeartbeat() {
    if (heartbeatTimer) clearTimeout(heartbeatTimer);
    if (pongTimer) clearTimeout(pongTimer);
  }

  socket.on('open', () => {
    log('INF', 'Registered tunnel connection', {
      connection: connectionId,
      ip: serverHost,
      protocol: 'wss',
    });
    scheduleHeartbeat();
  });

  socket.on('pong', () => {
    if (pongTimer) clearTimeout(pongTimer);
    scheduleHeartbeat();
  });

  socket.on('message', async (raw) => {
    let parsed: TunnelMessage;
    try {
      const envelope = JSON.parse(raw.toString());
      if (envelope?.type !== 'enc') return;
      parsed = decryptMessage(tunnelKey, envelope);
    } catch {
      return;
    }

    if (parsed.type === 'request') {
      const result = await forwardToLocalTarget(parsed);
      send(socket, result);
    } else if (parsed.type === 'tcp-open') {
      handleTcpOpen(socket, parsed.id, parsed.localTarget);
    } else if (parsed.type === 'tcp-data') {
      handleTcpData(parsed.id, parsed.dataBase64);
    } else if (parsed.type === 'tcp-close') {
      handleTcpClose(parsed.id);
    }
  });

  socket.on('close', (code, reason) => {
    clearHeartbeat();
    for (const local of tcpSockets.values()) {
      local.destroy();
    }
    tcpSockets.clear();
    log('WRN', 'Connection terminated', {
      connection: connectionId,
      error: `${code} ${reason.toString()}`.trim(),
    });
    log('INF', 'Retrying connection in 3s', { connection: connectionId });
    setTimeout(() => connect(info), 3000);
  });

  socket.on('error', (err) => {
    log('ERR', 'connection error', {
      connection: connectionId,
      error: err.message,
    });
  });
}

resolveConnectionInfo(TOKEN).then(connect, (err) => {
  log('ERR', 'failed to start', { error: (err as Error).message });
  process.exit(1);
});
