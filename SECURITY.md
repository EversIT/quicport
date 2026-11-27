# Security

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub's
"Report a vulnerability" button on the repository's Security tab, not in a
public issue. Include the affected version, what an attacker can do, and
how to reproduce it. You'll get an answer within a week.

## Security model in short

- Clients authenticate with a bearer token once, at `/bootstrap`, and get a
  client certificate signed by the server's CA in return. The QUIC control
  plane then requires that certificate (mutual TLS) plus the token.
- The server stores tokens only as SHA-256. Anyone with `ca.key` can mint
  client certificates - protect it like a password.
- Caddy only requests certificates for hostnames the server confirms via
  `/internal/ask-tls`, which listens on 127.0.0.1.
- Traffic between the server and the client is end-to-end encrypted inside
  the QUIC connection; Caddy and quicport-server see plain HTTP of routed
  requests, since they terminate TLS for the public side.
