# Security Policy

Thank you for helping keep **Halo Handheld** and its community servers safe.

## Reporting a Vulnerability

If you discover a **security vulnerability** — including dedicated server crashes/DoS, remote code execution, memory corruption, packet exploits, authentication/banlist bypasses, or directory/master-server abuse — **please do NOT open a public GitHub issue.**

Instead, report it privately through one of these channels:

1. **GitHub Private Vulnerability Reporting:** Use the **Security → Report a vulnerability** tab on this repository (preferred).
2. **Discord:** Join **https://discord.pocketce.win/** and DM a maintainer directly with `[Security]` at the top of your message.

Please include:
- A brief summary and impact
- Affected component (`halo-server`, `halo-directory`, `halo-psp`, `halo-cook`, or installer) and version (e.g., `BETA 1.0.0`)
- Steps or a minimal proof-of-concept to reproduce

## Scope

- **In scope:** Dedicated server (`halo-server`), directory/master server (`halo-directory`), wire protocol parsing (`halo-net`), asset cooker (`halo-cook`), installer scripts, and PSP client networking.
- **Out of scope:** Gameplay balance, normal crashes/glitches without security impact (please use the standard Bug Report issue template for those), and third-party services.

Do **not** run load tests, fuzzing, or exploit attempts against live public community servers — please reproduce issues against your own local `halo-server` instance.
