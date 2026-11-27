//! `quicport-server init` and `quicport-server token`.
use quicport_server::pki::{generate_ca, generate_token, hash_token, CertAuthority};
use std::path::{Path, PathBuf};

pub fn arg_value(flag: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

pub fn print_help() {
    println!(
        "quicport-server {version}

USAGE:
    quicport-server [--config quicport.toml]
        Run the server. Without --config (or QUICPORT_CONFIG), BACKEND_URL
        selects an HTTP control plane instead.

    quicport-server init --hostname tunnel.example.com [--dir DIR]
        Create a CA, the control-plane certificate and a quicport.toml
        with one example tunnel in DIR (default: current directory).

    quicport-server token
        Print a new client token and the token_sha256 for quicport.toml.

ENVIRONMENT:
    PORT                  public HTTP ingress port (default 8080)
    CONTROL_QUIC_PORT     QUIC control plane port (default 8444)
    INTERNAL_PORT         ask-tls endpoint on 127.0.0.1 (default 8081)
    TRUST_PROXY           true when behind a reverse proxy (X-Forwarded-For)
    RATE_LIMIT_PER_MINUTE requests per client IP and minute (default 300)",
        version = env!("CARGO_PKG_VERSION")
    );
}

pub fn token() -> anyhow::Result<()> {
    let token = generate_token();
    println!("token:        {token}");
    println!("token_sha256: {}", hash_token(&token));
    println!();
    println!("Put token_sha256 into the [[tunnel]] entry and give the token to the client.");
    Ok(())
}

fn write_new(dir: &Path, name: &str, contents: &str) -> anyhow::Result<PathBuf> {
    let path = dir.join(name);
    if path.exists() {
        anyhow::bail!("{} already exists - not overwriting it", path.display());
    }
    std::fs::write(&path, contents)?;
    Ok(path)
}

pub fn init() -> anyhow::Result<()> {
    let hostname = arg_value("--hostname")
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "--hostname is required: the public name clients connect to, e.g. tunnel.example.com"
            )
        })?;
    let dir = PathBuf::from(arg_value("--dir").unwrap_or_else(|| ".".to_string()));
    std::fs::create_dir_all(&dir)?;
    for name in [
        "quicport.toml",
        "ca.pem",
        "ca.key",
        "server.pem",
        "server.key",
    ] {
        if dir.join(name).exists() {
            anyhow::bail!(
                "{} already exists - not overwriting it",
                dir.join(name).display()
            );
        }
    }

    let ca = generate_ca("quicport CA")?;
    let authority = CertAuthority::from_pem(&ca.cert, &ca.key)?;
    let server = authority.issue_server(vec![hostname.clone()])?;
    let token = generate_token();

    write_new(&dir, "ca.pem", &ca.cert)?;
    write_new(&dir, "ca.key", &ca.key)?;
    write_new(&dir, "server.pem", &server.cert)?;
    write_new(&dir, "server.key", &server.key)?;
    let config = write_new(
        &dir,
        "quicport.toml",
        &format!(
            r#"[server]
# Name clients bootstrap against and dial (QUIC). Point it at this server.
public_hostname = "{hostname}"
# quic_port = 8444
ca_cert = "ca.pem"
ca_key = "ca.key"
server_cert = "server.pem"
server_key = "server.key"

[[tunnel]]
id = "example"
token_sha256 = "{hash}"

[[tunnel.route]]
protocol = "http"
hostname = "app.{hostname}"
local_target = "http://127.0.0.1:3000"

# [[tunnel.route]]
# protocol = "tcp"
# remote_port = 2222
# local_target = "127.0.0.1:22"
"#,
            hash = hash_token(&token)
        ),
    )?;

    println!(
        "Created {} and the CA/server certificates next to it.",
        config.display()
    );
    println!();
    println!("Client token for tunnel \"example\" (shown only once):");
    println!("    {token}");
    println!();
    println!("Next steps:");
    println!("  1. Keep ca.key secret - it signs every client certificate.");
    println!("  2. Point {hostname} and app.{hostname} at this server.");
    println!("  3. quicport-server --config {}", config.display());
    println!("  4. On the client: quicport --server https://{hostname} --token <token>");
    Ok(())
}
