# Halo Handheld — Ansible + Docker Compose Server Guide

Production-hardened, modular Ansible roles + Docker Compose stack for **Ubuntu 24.04 LTS** (Linode Nanode 1 GB, DigitalOcean, Hetzner, or baremetal).

---

## Layout

```text
deploy/
├── Dockerfile.server           # Multi-stage Rust -> minimal debian-slim (UID 10001, zero assets)
├── compose.yaml                # Local reference compose
├── probe_udp.py                # Zero-dependency live `HLRY` UDP discovery & RTT probe
└── ansible/
    ├── ansible.cfg             # ControlMaster SSH reuse, pipelining, YAML output
    ├── requirements.yml        # Pinned collections (`ansible.posix`, `community.general`)
    ├── inventory.example.ini   # Copy to `inventory.ini` (gitignored)
    ├── group_vars/all.yml      # Data-driven `halo_lobbies` list + security & build settings
    ├── site.yml                # Day-1: OS hardening, swap, sysctl, SSH, UFW, fail2ban, Docker
    ├── deploy.yml              # Day-2: Build image, sync private packs, render compose, live UDP check
    └── roles/
        ├── base_security/      # Swap, 4 MB UDP sysctl, journald caps, 00-hardening SSH, fail2ban, UFW
        ├── docker_host/        # Official Docker CE + hardened daemon.json (`live-restore`, `icc: false`)
        └── halo_server/        # Pack pre-flight + checksum copy, remote/local build, compose.yaml.j2, UDP probe
```

---

## 1. Install Ansible on Your Mac (One Time)

```bash
brew install ansible
cd ~/Desktop/halo-handheld/deploy/ansible
ansible-galaxy collection install -r requirements.yml
```

---

## 2. Configure Your Inventory (One Time)

```bash
cd ~/Desktop/halo-handheld/deploy/ansible
cp inventory.example.ini inventory.ini
```

Edit `inventory.ini` (gitignored — your VPS IP is never committed):
```ini
[halo_servers]
halo-us-east ansible_host=YOUR_SERVER_IP ansible_user=halo ansible_ssh_private_key_file=~/.ssh/id_ed25519_halo_linode
```

Make sure your **Linode Cloud Firewall** allows inbound:
- `TCP 22` (SSH — narrowed to your Mac's public IP `/32`)
- `UDP 27400-27402` (Halo lobbies)

---

## 3. Day-1 Bootstrap & Security Hardening (`site.yml`)

On a brand-new Linode (where only `root` exists initially), pass `-e ansible_user=root` for the very first run:

```bash
cd ~/Desktop/halo-handheld/deploy/ansible
ansible-playbook site.yml -e ansible_user=root
```

What `site.yml` does safely and idempotently:
- Creates a 1 GB swapfile + sets `vm.swappiness=10` and 4 MB UDP socket buffers (`sysctl`).
- Caps `systemd-journald` to `150M` / `14day` so OS logs never fill the 25 GB SSD.
- Creates non-root user `halo`, installs your SSH key, **asserts `authorized_keys` is non-empty**, then writes `/etc/ssh/sshd_config.d/00-halo-hardening.conf` (beats Ubuntu's `50-cloud-init.conf` under first-match-wins!) to disable root & password SSH.
- Enables `fail2ban`, `unattended-upgrades` (no surprise mid-match reboots), and `ufw` (`22/tcp`, `27400:27402/udp`).
- Installs Docker CE + Compose plugin with hardened `/etc/docker/daemon.json` (`live-restore: true`, `icc: false`, `no-new-privileges: true`, rotating logs).

*(Every run after Day-1 uses `ansible_user=halo` from `inventory.ini` — no `-u root` needed!)*

---

## 4. Build, Deploy & Live-Verify (`deploy.yml`)

Run one command — **no Docker Desktop required on your Mac**:

```bash
cd ~/Desktop/halo-handheld/deploy/ansible
ansible-playbook deploy.yml
```

What `deploy.yml` does automatically:
1. **Pre-flight checks** your local `packs/{beavercreek,...}` on your Mac before touching the server.
2. **Uploads only changed `.hpak` files** (checksum-verified, read-only bind mount `/opt/halo/packs:/packs:ro`).
3. **Builds `halo-server`** from a clean `git archive HEAD` (~2 MB, zero game assets) on the Linode with `CARGO_BUILD_JOBS=1`, then deletes the temp source dir and prunes dangling layers.
   *(If you later install Docker/OrbStack on your Mac, pass `-e build_mode=local` for fast local `buildx` cross-builds that skip upload when the image ID hasn't changed!)*
4. **Renders `/opt/halo/compose.yaml`** from `halo_lobbies` in `group_vars/all.yml`.
5. **Starts the containers headless** (`restart: unless-stopped`, `read_only: true`, `cap_drop: [ALL]`, `UID 10001`).
6. **Probes every enabled lobby over real `HLRY` UDP** and prints e.g.:
   `OK 127.0.0.1:27400 rooms=1 code=SLAYER01 info='0/6 BATTLE CREEK' rtt=0.8ms`

---

## 5. Test Externally From Your Mac & Tail Live Logs

Verify the full internet path (Mac → Linode Cloud Firewall → UFW → Docker → `halo-server`) without even picking up a PSP:

```bash
python3 ~/Desktop/halo-handheld/deploy/probe_udp.py YOUR_SERVER_IP 27400
```

Tail live server logs anytime:
```bash
ssh -i ~/.ssh/id_ed25519_halo_linode halo@YOUR_SERVER_IP \
  "docker compose -f /opt/halo/compose.yaml logs -f --tail=100"
```

Check container health, uptime, and RAM/CPU:
```bash
ssh -i ~/.ssh/id_ed25519_halo_linode halo@YOUR_SERVER_IP \
  "docker compose -f /opt/halo/compose.yaml ps && docker stats --no-stream"
```

---

## 6. Enabling 2 or 3 Lobbies (or Adding a New Region)

- **Enable Blood Gulch (27401) or Hang 'Em High (27402):** Set `enabled: true` (and optional `bot_backfill: true`) in `group_vars/all.yml`, then run:
  ```bash
  ansible-playbook deploy.yml --tags packs,config,start,verify
  ```
- **Add a second VPS (`us-west`, `eu-west`):** Add its IP to `inventory.ini`, run `ansible-playbook site.yml -u root --limit halo-us-west`, then `ansible-playbook deploy.yml --limit halo-us-west`.

---

## 7. Grafana Cloud Free Monitoring (Optional — Outbound HTTPS Only)

Tracks live lobbies via HDIR v1 UDP Ping, **region connection stats** (join share, joins over time, matches by region & map), host CPU/RAM/disk/network, Docker container health, and optional `[STATS]` logs in Loki — **~15 MB RAM, zero new inbound ports, <3% of Grafana Cloud Free's 10,000 series quota**.

1. Sign up for **Grafana Cloud Free** and create an **Access Policy** with scope `metrics:write` (plus `logs:write` if enabling Loki).
2. Copy the credentials block from `deploy/ansible/secrets.example.yml` into your gitignored `deploy/ansible/secrets.yml`.
3. Deploy the agent to every server:
   ```bash
   cd ~/Desktop/halo-handheld/deploy/ansible
   ansible-playbook monitoring.yml
   ```
4. In Grafana Cloud → **Dashboards → Import**, upload `deploy/monitoring/grafana-dashboard.json` and pick your Prometheus (and optional Loki) datasource.
5. *(Optional)* Configure a Discord Webhook under **Alerting → Contact points**, then import `deploy/monitoring/grafana-alerts.yaml` (replace `__PROMETHEUS_UID__` with your datasource UID) for downtime, high-RAM, disk, and crashloop alerts.
