# Changelog — Halo Handheld (`halo-psp-port`)

## [Unreleased]

### Bug fixes:
- Servers that miss a refresh stay visible but cannot be joined until they reply. Delayed replies no longer reopen full or locked rooms. No protocol change.
- Dedicated matches now wait for a clear respawn point. A mid-match join with no safe start returns to the lobby. Replacing a bot clears its vehicle assignment, idle timer and hit history. No wire format or simulation revision bump.

### New features:

### Improvements:
