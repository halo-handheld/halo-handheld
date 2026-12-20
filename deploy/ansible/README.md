# Halo Handheld — Ansible + Docker Compose Server Guide

Reusable, hardened provisioning and deployment for **Ubuntu 24.04 LTS** VPS nodes (Linode Nanode 1 GB, DigitalOcean, Hetzner, or baremetal).

---

## 1. Install Ansible on Your Mac (One Time)

```bash
brew install ansible
ansible-galaxy collection install ansible.posix community.general
```

---

## 2. Configure Your Inventory (One Time)

```bash
cd ~/Desktop/halo-handheld/deploy/ansible
cp inventory.example.ini inventory.ini
```

Edit `inventory.ini` (gitignored — your IP is never committed):
```ini
[halo_servers]
halo-us-east ansible_host=<US_EAST_IP> ansible_user=root ansible_ssh_private_key_file=~/.ssh/id_ed25519_halo_linode
```

Make sure your **Linode Cloud Firewall** allows inbound:
- `TCP 22` (SSH — from your IP `/32`)
- `UDP 27400-27402` (Halo lobbies)

---

## 3. Provision & Harden the Server (First Run)

```bash
cd ~/Desktop/halo-handheld/deploy/ansible
ansible-playbook site.yml
```

This single idempotent command:
1. Installs `ufw`, `fail2ban`, `unattended-upgrades`, `rsync`, and official Docker Engine + Compose plugin.
2. Creates a 1 GB swapfile (safety net on a 1 GB Nanode).
3. Creates a non-root `halo` user with your SSH key.
4. Disables SSH root login & password authentication.
5. Enables `fail2ban` + automatic security updates + `ufw` (`22/tcp`, `27400:27402/udp`).
6. Uploads `compose.yaml` to `/opt/halo/compose.yaml` and syncs your private local MP map packs (`beavercreek`, `bloodgulch`, `hangemhigh`) to `/opt/halo/packs`.

**Right after the first run succeeds**, edit `inventory.ini` and change `ansible_user=root` → **`ansible_user=halo`** (since root SSH is now disabled!).

---

## 4. Build & Push the `halo-server` Docker Image

Building on your Mac with Docker Buildx keeps the 1-vCPU Nanode fast and completely free of Rust build tools:

```bash
cd ~/Desktop/halo-handheld

# Build linux/amd64 image on your Mac
docker buildx build --platform linux/amd64 \
  -f deploy/Dockerfile.server \
  -t halo-server:alpha-1.0.0 \
  --load .

# Stream the image directly to your Linode over SSH (~80 MB image)
docker save halo-server:alpha-1.0.0 | gzip | \
  ssh -i ~/.ssh/id_ed25519_halo_linode halo@<US_EAST_IP> "gunzip | docker load"
```

---

## 5. Start the Server Headless

Start **Lobby 1** (Battle Creek FFA on UDP `27400`):
```bash
cd ~/Desktop/halo-handheld/deploy/ansible
ansible-playbook site.yml --tags start
```

Or enable **all 3 lobbies** (`27400` Battle Creek FFA, `27401` Blood Gulch 3v3 Team Slayer, `27402` Hang 'Em High FFA):
```bash
ansible-playbook site.yml --tags start -e enable_multi_lobby=true
```

*(You can also run directly on the VPS: `cd /opt/halo && docker compose up -d` or `docker compose --profile multi-lobby up -d`.)*

---

## 6. Tail Live Logs & Monitor

```bash
# Tail live logs (all lobbies):
ssh -i ~/.ssh/id_ed25519_halo_linode halo@<US_EAST_IP> \
  "docker compose -f /opt/halo/compose.yaml logs -f --tail=100"

# Check container status, uptime, and RAM/CPU:
ssh -i ~/.ssh/id_ed25519_halo_linode halo@<US_EAST_IP> \
  "docker compose -f /opt/halo/compose.yaml ps && docker stats --no-stream"
```

Logs auto-rotate via Docker's `json-file` driver (`max-size: 10m`, `max-file: 5`) so disk space can never fill up.

---

## 7. Updating Later (New Server Build or Map Packs)

1. Rebuild & stream the new image tag (Step 4).
2. Re-sync packs (if changed) and restart:
```bash
cd ~/Desktop/halo-handheld/deploy/ansible
ansible-playbook site.yml --tags deploy,start
```

To add a second region (e.g. `us-west` or `eu-west`), just add another line to `inventory.ini` and run `ansible-playbook site.yml`!
