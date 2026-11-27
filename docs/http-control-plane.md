# HTTP control plane

Instead of `quicport.toml`, quicport-server can ask your own service which
tokens and routes exist. Start it with `BACKEND_URL` (and no `--config`):

```bash
BACKEND_URL=https://api.internal.example.com \
TUNNEL_INTERNAL_SECRET=change-me \
PUBLIC_HOSTNAME=tunnel.example.com \
TUNNEL_CONTROL_TLS_CERT=$(base64 -w0 server.pem) \
TUNNEL_CONTROL_TLS_KEY=$(base64 -w0 server.key) \
TUNNEL_CA_CERT=$(base64 -w0 ca.pem) \
quicport-server
```

The three PEM variables are base64-encoded. Your service signs client
certificates with the same CA. Every request carries
`x-tunnel-internal-secret: <TUNNEL_INTERNAL_SECRET>` when the secret is set;
reject requests without it.

All bodies are JSON with camelCase keys.

## `POST /api/v1/tunnels/validate`

Called for every QUIC handshake.

```json
{ "token": "qp_..." }
```

Answer `200` with

```json
{
  "valid": true,
  "tunnelId": "home",
  "routes": [
    { "protocol": "HTTP", "hostname": "app.example.com", "localTarget": "http://127.0.0.1:3000" },
    { "protocol": "TCP", "remotePort": 2222, "localTarget": "127.0.0.1:22" }
  ]
}
```

Anything else (`valid: false`, non-2xx, timeout) rejects the client.

## `POST /api/v1/tunnels/bootstrap`

`POST https://<PUBLIC_HOSTNAME>/bootstrap` is passed through to this
endpoint unchanged, status and body included. Request: `{ "token": "..." }`.
Success response:

```json
{
  "valid": true,
  "tunnelId": "home",
  "serverUrl": "https://tunnel.example.com",
  "quicPort": 8444,
  "clientCert": "-----BEGIN CERTIFICATE-----...",
  "clientKey": "-----BEGIN PRIVATE KEY-----...",
  "caCert": "-----BEGIN CERTIFICATE-----..."
}
```

The client certificate needs the `clientAuth` extended key usage.

## `GET /api/v1/tunnels/routes/hostname-exists?hostname=app.example.com`

Answers Caddy's on-demand TLS check: `{ "exists": true }` lets Caddy request
a certificate for that hostname.

## `POST /api/v1/tunnels/internal/metrics`

Sent periodically per connected tunnel:

```json
{
  "tunnelId": "home",
  "connectedReplicas": 1,
  "replicas": [
    {
      "id": "…",
      "hostname": "laptop",
      "platform": "linux",
      "arch": "x86_64",
      "originIp": "198.51.100.4",
      "connectedAt": "2026-01-01T12:00:00Z"
    }
  ],
  "bytesDelta": 12345,
  "requestsTotal": 10,
  "errorsTotal": 0,
  "status2xx": 9,
  "status3xx": 1,
  "status4xx": 0,
  "status5xx": 0
}
```

Answer `{ "suspended": true }` to disconnect the tunnel's clients.

## `POST /api/v1/tunnels/internal/logs`

```json
{
  "tunnelId": "home",
  "entries": [
    { "time": "2026-01-01T12:00:00Z", "type": "http", "method": "GET", "path": "/", "status": 200, "durationMs": 12 },
    { "time": "2026-01-01T12:00:01Z", "type": "tcp-open", "remotePort": 2222 }
  ]
}
```

The response is ignored.
