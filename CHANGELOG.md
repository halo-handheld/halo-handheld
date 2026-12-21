# Changelog — Halo Handheld (`halo-psp-port`)

## [Unreleased]

### Bug fixes:
- Dedicated servers retain the correct callsign on disconnect and clear map votes when a player leaves. No wire or simulation revision change.
- Dedicated matches now keep the final score if players leave the scoreboard or their result confirmations are lost. No wire or simulation revision change.
- Servers that miss a refresh stay visible but cannot be joined until they reply. Delayed replies no longer reopen full or locked rooms. No protocol change.
- Dedicated matches now wait for a clear respawn point. A mid-match join with no safe start returns to the lobby. Replacing a bot clears its vehicle assignment, idle timer and hit history. No wire format or simulation revision bump.

### New features:

### Improvements:
