# Running as a service

For a permanent tunnel (e.g. on a Raspberry Pi or home server) the
tunnel-client needs to run as a background service that comes back up
automatically after a reboot.

::: tip With Docker this is already handled
The `docker run` command from the [Quickstart](/en/tunnel/quickstart)
includes `--restart unless-stopped` - Docker restarts the container
automatically after a reboot or crash. For most setups you don't need this
page. It's for setups without Docker (see
[Configuring the tunnel-client](/en/tunnel/client-config#without-docker-binary-directly)).
:::

::: warning No standalone download package
There's no release with prebuilt binaries yet - only the Docker images. The
source isn't public, so building it yourself isn't an option either. The
`eversitd` paths in the Linux/NixOS sections below assume you've
[extracted the binary from the Docker image](#extracting-the-binary-from-the-docker-image)
(Linux only, amd64/arm64, needs a reasonably recent glibc). See
[Configuring the tunnel-client](/en/tunnel/client-config#without-docker-binary-directly)
for details.
:::

## Linux (systemd)

Create `/etc/systemd/system/eversit-tunnel.service`:

```ini
[Unit]
Description=Eversit tunnel-client
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
Environment=TUNNEL_TOKEN=your-token
ExecStart=/usr/local/bin/eversitd
Restart=always
RestartSec=3
User=eversit

[Install]
WantedBy=multi-user.target
```

Enable and start:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now eversit-tunnel.service
```

View logs:

```bash
journalctl -u eversit-tunnel.service -f
```

::: tip
`Restart=always` is enough in most cases - the tunnel-client already retries
the connection to the tunnel server every 3 seconds on its own (see
[Configuring the tunnel-client](/en/tunnel/client-config)). systemd here
only handles restarting if the _process_ itself crashes.
:::

## NixOS

The Linux instructions above (systemd unit + `/usr/local/bin/eversitd`)
don't work directly on NixOS: the binary extracted from the Docker image is
dynamically linked against glibc and expects the loader at the classic FHS
path (`/lib64/ld-linux-x86-64.so.2`), which doesn't exist on NixOS - it
typically fails to start with `No such file or directory`, even though the
file exists. Two options:

1. **Docker/Podman (simplest, no special handling needed)**: set
   `virtualisation.docker.enable = true;` (or
   `virtualisation.podman.enable = true;`) in your `configuration.nix`,
   rebuild, then use the ordinary `docker run` command from the
   [Quickstart](/en/tunnel/quickstart) - it runs inside the container's own
   Ubuntu 24.04 environment, so the host's glibc version doesn't matter.
2. **`nix-ld`**: set `programs.nix-ld.enable = true;` in your
   `configuration.nix` and rebuild - `nix-ld` provides a loader at the path
   glibc binaries expect. After that, the
   [binary extracted from the Docker image](#extracting-the-binary-from-the-docker-image)
   runs directly.

## Windows

There's currently **no way** to run tunnel-client natively as a service on
Windows: there's no prebuilt `.exe`, and the source isn't public, so you
can't build one yourself. Use **Docker Desktop** with the `docker run`
command from the [Quickstart](/en/tunnel/quickstart) instead (including
`--restart unless-stopped`) - Docker Desktop itself runs as a Windows
service and brings the container back up automatically after a reboot.

## macOS

There's currently **no way** to run tunnel-client natively as a service on
macOS: there's no prebuilt binary, and the source isn't public, so you
can't build one yourself. Use **Docker Desktop** with the `docker run`
command from the [Quickstart](/en/tunnel/quickstart) instead (including
`--restart unless-stopped`).

## Extracting the binary from the Docker image

The Linux instructions above assume a local `/usr/local/bin/eversitd`. Since
there is no separate download package (yet), get the binary from the
official image:

```bash
docker create --name tunnel-client-extract eversit/eversitd
docker cp tunnel-client-extract:/usr/local/bin/app ./eversitd
docker rm tunnel-client-extract
chmod +x ./eversitd
```

`eversitd` is a single, dependency-free program - `./eversitd` is enough, no
runtime (Node.js, Python, ...) needed. The image contains Linux builds for
amd64 and arm64; running the extracted binary on a mismatched architecture
fails with `exec format error`.
