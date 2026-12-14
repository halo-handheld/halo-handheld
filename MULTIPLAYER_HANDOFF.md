# Multiplayer handoff · MP-03 complete

**Resume at MP-04.** Work one checkpoint at a time. Each checkpoint should have its own tests, a handoff update and a commit. Stop at a clean boundary to conserve credits.

| Checkout | Location |
| --- | --- |
| Multiplayer branch | `codex/multiplayer`, forked from `main` at `4c103b6` |
| Multiplayer worktree | `<HOME>/.codex/worktrees/multiplayer/halo-psp-port` |
| Gemini's main worktree | `<HOME>/Desktop/test-work/halo-psp-port` |

## Resume with Gemini or Codex

Open the existing multiplayer directory in the other agent. Leave the main checkout in place. Only one agent should edit the multiplayer checkout at a time.

```sh
cd <HOME>/.codex/worktrees/multiplayer/halo-psp-port
git status -sb
git log -1 --oneline
git log --oneline main..HEAD
```

The current branch should be `codex/multiplayer`. Read [AGENTS.md](AGENTS.md), the [plan](docs/multiplayer.md) and [lobby preview](docs/multiplayer.html#preview). Keep the PSP build, PPSSPP staging and hardware installation on hold. The normal build command stages files in a shared emulator directory even from a different worktree.

## MP-03 · Menu and 480 × 272 lobby

Multiplayer now routes through Local Practice, Host Ad Hoc (setup only), Join Ad Hoc (unavailable) and Back. The local map and bot launcher is unchanged. No radio discovery, peer or network launch exists yet. Keep Join disabled until the transport works.

- [Frontend](crates/halo-menu/src/lobby/frontend.rs) owns the room lifecycle. A fresh host defaults to Battle Creek with zero bots, falls back to Blood Gulch if it is the only installed multiplayer map and rejects uninstalled maps. A guest seat stays open even when the optional bot presets are selected.
- [Layout](crates/halo-menu/src/lobby/view.rs) emits the roster, focused actions, blocked reason, rules and exit confirmation. [PSP menu adapter](crates/halo-psp/src/menu_ui.rs) uses the existing panel, font and highlight functions. The main checkout has moved since the fork. Reconcile the PSP menu changes at integration.
- [Five MP-03 tests](crates/halo-menu/tests/multiplayer_ui.rs) and 19 regression tests passed. Repeat with filters `multiplayer_ui`, `lobby::`, `phase9_menu_tests`, `difficulty_launch` and `HALO_TEST_PACKS="$HOME/.config/ppsspp/PSP/GAME/HALO/packs"` for the installed font metrics. Without this variable the layout test checks the fallback font only.
- Host previews used real draw commands, local UI fonts and selection art against a plain backdrop. PSP compilation, live ring rendering, PPSSPP verification and hardware testing remain deferred. No EBOOT was built or staged.

**Next commit — MP-04 only.** Work on versioned message encoding and admission tests. Keep it separate from the UI and PSP runtime. Do not remove the setup-only launch guard until both players can load in sync.

## MP-02 · Lobby controls

[Controller](crates/halo-menu/src/lobby/input.rs) now owns per-seat focus, rule drafts, input edges and leave confirmation. It uses the same directional repeat and analog thresholds as the offline menu. It has no reference to offline settings. MP-03 connects it to the host setup screen.

- Construct with `Controller::new(seat, entry_sample)` using the actual tick that opened the room. Supply centered axes (128, 128) for a neutral stick. Feed one sample per tick to `update`. The guest controller currently exercises a shared host-side lobby in tests. Future network code must route guest intent to the host.
- Render `page()`, `rows()`, `focused()` and `displayed_rules(&room)`. Use `room.can_start(controller.seat())` for the blocked reason. Keep an empty guest seat visible. Never invent a peer or start a solo match through this path.
- Cross on the room’s Bots row changes the live rule immediately. Edit Rules uses a draft. Back discards it, Apply commits once, and a revision change closes a stale draft. Only the host can start. A Load effect freezes rules for a future loading handshake. It is not permission to begin play.
- Before exposing unimplemented modes, gate map availability, bot support and match launch in the integration layer. Keep the offline menu fully usable.

All 18 focused tests passed, including 7 new [pad tests](crates/halo-menu/src/lobby/input/tests.rs), 5 MP-01 tests and 6 existing menu, controls and checkpoint tests. Repeat the command below with filters `lobby::`, `step_9_` and `mp_pause_menu` individually, checking temperature each time.

## MP-01 · Host lobby rules

[halo-menu/src/lobby.rs](crates/halo-menu/src/lobby.rs) is a small, allocation-free host state machine exported by [halo-menu](crates/halo-menu/src/lib.rs). MP-03 uses it in the setup menu. Network gameplay remains pending.

- New room defaults to Battle Creek, Slayer, 15 points and Bots Off. Both human seats are required. Optional presets allow one or two FFA bots or a balanced pair in Team Slayer.
- Only the host can commit valid rules and freeze a launch. A changed roster or rule revision clears both confirmations. A departure reopens the guest seat, including during loading.
- Readiness uses explicit values and revisions. The future transport must authenticate seat ownership, reject old sessions and sequence updates within a revision. A revision alone cannot order two different Ready values for the same rules.
- The separate Link Check tool on main proves neither gameplay nor a live connection. The room state currently has no radio or player simulation integration.

All five focused host tests passed. Run the following in this worktree, observing the repository's thermal limit before testing.

```sh
python3 tools/dev.py temp
CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true python3 tools/dev.py test 'lobby::'
python3 tools/dev.py temp
```

## Small next checkpoints

| ID | Deliverable | Stop when |
| --- | --- | --- |
| MP-04 | Define a bounded two-peer message codec and session admission rules. | Host round-trip tests reject malformed, stale and reordered messages, including old readiness for the same revision. |
| MP-05 | Drive two lobby controllers over a local test transport. | Simulated join, rule change, cancellation, disconnect and rejoin converge under duplicate and dropped messages. |
| MP-06 | Connect native ad hoc discovery and teardown independently of gameplay. | The diagnostic and game use distinct IDs. Validate in the emulator and on the PSP pair when available. |
| MP-07 | Split human input, ownership and respawn state from bots. | Two human streams advance a single world tick. Neither human enters the bot respawn path. |
| MP-08 | Connect synchronized loads, 1v1, scoring and rematch. | Both devices finish a no-bot Battle Creek duel, agree on results and rematch. Profile before unlocking bots or online play. |

## Integration

Wait until Gemini finishes the main-branch edits. Review both histories and both working trees. Reconcile the latest main changes in this multiplayer checkout first, especially menu, HUD and simulation work. Rerun affected tests. Merge the reviewed branch into main from the main checkout only when both sides are ready. Preserve unrelated files and commits.
