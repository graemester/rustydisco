# Deployment

Target: Debian 12 (Bookworm) on both hosts.

## Hosts

- **icculus** (192.168.12.20) — runs rustydisco binary + Navidrome
- **oh** (64.20.56.227, SSH port 2223) — Apache reverse proxy, TLS termination

## Prerequisites

- Rust toolchain on icculus
- SSH key access from icculus to oh: `ssh -p 2223 oh.higrae.me`
- A record: `disco.higrae.me` → `64.20.56.227` (Cloudflare, DNS only / gray cloud)

## 1. Build

```sh
cd ~/rustydisco
cargo build --release
```

## 2. Install on icculus

```sh
sudo mkdir -p /opt/rustydisco/static
sudo cp target/release/rustydisco /opt/rustydisco/
sudo cp -r static/* /opt/rustydisco/static/
sudo cp .env.example /opt/rustydisco/.env
sudo chown -R ged:ged /opt/rustydisco
```

Edit `/opt/rustydisco/.env`.

## 3. systemd

```sh
sudo cp deploy/rustydisco.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable rustydisco
sudo systemctl start rustydisco
```

Verify: `curl -s http://localhost:3080/api/disco/status | jq .`

## 4. LE cert on oh

A record must be live first. Verify: `dig disco.higrae.me`

```sh
ssh -p 2223 oh.higrae.me
sudo certbot certonly --apache -d disco.higrae.me
```

## 5. Apache vhost on oh

From icculus:

```sh
scp -P 2223 deploy/disco.higrae.me.conf oh.higrae.me:/tmp/
ssh -p 2223 oh.higrae.me
```

On oh:

```sh
sudo cp /tmp/disco.higrae.me.conf /etc/apache2/sites-available/
sudo a2enmod proxy proxy_http proxy_wstunnel rewrite ssl
sudo a2ensite disco.higrae.me
sudo apache2ctl configtest
sudo systemctl reload apache2
```

## 6. Verify

```sh
curl -s https://disco.higrae.me/api/disco/status | jq .
```

## 7. ntfy

Subscribe to topic `disco-bat-signal` in the ntfy app.

---

## Updates

```sh
cd ~/rustydisco
git pull
cargo build --release
sudo systemctl stop rustydisco
sudo cp target/release/rustydisco /opt/rustydisco/
sudo cp -r static/* /opt/rustydisco/static/
sudo systemctl start rustydisco
```

## Logs

```sh
journalctl -u rustydisco -f
```

## Traffic path

```
client → oh:443 (Apache)
  → 10.66.0.20:3080 (WireGuard)
    → localhost:4533 (Navidrome)
```

No new ports or firewall changes.

## Cert renewal

Certbot timer on oh. Same per-subdomain HTTP-01 pattern as other `*.higrae.me` services.
