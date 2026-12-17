# Handheld multiplayer adapters

`halo-net` is a safe, allocation-free Rust library. It depends on the common pack format for game enums and stable map IDs. It has no platform SDK, input, renderer, clock or filesystem dependency.

| Boundary | Responsibility |
| --- | --- |
| [Lobby](src/lobby.rs) | One authoritative room, two human seats, rules, readiness, launch gate and revision |
| [Content](src/lobby/content.rs) | Typed map identities, map-indexed digests and negotiated capabilities |
| [Protocol](src/lobby/protocol.rs) | Versioned little-endian messages, host admission, guest confirmation and expiration |
| [Transport](src/transport.rs) | Nonblocking datagrams, bounded receive work, scheduling and cancellation |
| [Play](src/play.rs) | Countdown, normalized two-seat movement and snapshot packets |
| [Discovery](src/discovery.rs) | Optional group browser, stable selection keys and display labels |
| [PSP implementation](../halo-psp/src/adhoc/link.rs) | PDP sockets, port and MAC checks, peer enumeration and platform errors |

## Adding a handheld

1. Implement `Transport` using an address type that fits the platform. It can be a local peer handle, a network address or a relay route. It must compare consistently for a session. Validate the selected route right before admission. Never use a list index as identity. A seat belongs to a session and is independent of a device address.
2. Return one complete datagram, Idle or Discarded per receive. Keep the adapter nonblocking. Drop sends on a full queue. An unrecoverable error closes the session. Release all owned resources on drop, including after partially completed setup.
3. Implement `Discovery` for browsing. A stable key must survive list reordering. Never silently replace a vanished selection. Direct invitations can bind a transport without browsing. Reserve distinct product and service identifiers for platform diagnostics.
4. Supply a monotonic wrapping millisecond clock, new nonzero session and attempt seeds, and a cached `Manifest`. Use `Admission::compatible` before presenting editable options. The controller and renderer stay outside the network library.
5. Run the [mixed address test](tests/portable.rs), protocol fixtures and platform-specific failure cases. Then test repeated cancellation, device sleep, packet loss and timeouts on the intended hardware pair.

## Cross-device compatibility

The PSP currently hashes complete local packs. Its checks are deliberately conservative. Before enabling a Vita, 3DS or other port with different cooked assets, generate a common simulation digest upstream from canonical map collision, object placements, spawn data, gameplay rules and any relevant AI data. Verify the local cooked files against a platform-specific install manifest before advertising the common digest. Keep zero for unavailable maps. Never accept mismatched data merely to allow a connection.

HPLB v1 carries the simulation revision, two ordered map digests and capability flags. Address formats and display names stay local. Preserve the golden bytes or negotiate a new protocol version. Bump the simulation revision for incompatible gameplay changes. These compatibility checks do not authenticate internet users.

Sharing the protocol does not establish a radio path. Cross-device play needs mutually reachable endpoints, for example compatible IP adapters on a LAN or a relay. Native PSP ad hoc remains a separately tested backend. No connectivity to another handheld platform has been demonstrated.

## Reusing the menu

[Network](../halo-menu/src/lobby/network.rs) is the optional menu coordinator. Implement its Backend trait to supply the adapter, local manifest, fresh seeds and user-facing failures. Attach once to a menu, feed input to MenuState, then service Network with the same sample and monotonic milliseconds. Service the exit frame as well. The first screen appears before storage I/O. The coordinator retains the manifest for scans, subscribes to no external threads and drops its adapter on exit.

The [PSP backend](../halo-psp/src/mp_backend.rs) and [menu integration tests](../halo-menu/tests/mp06/menu.rs) demonstrate the frame order. A different frontend can drive the shared Link directly. Keep platform button codes, sound, fonts and screen sizes out of the shared protocol.

## Coordinating two map loads

[Load state](src/lobby/load.rs) runs inside each lobby. The app owns the loader and world. HPLB keeps its 24-byte v1 header and 37-byte maximum. Simulation revision 3 introduced kinds 8 and 9. Revision 4 introduced movement. Revision 5 added the melee action, animation state and round results. Revision 6 added the two inventory slots and the change action. Revision 7 added fire, reload and hit feedback. Revision 8 added map item state and interaction. Revision 9 added active projectiles. Both endpoints need revision 10 for impact history. A load carries a nonzero round ID, the selected map digest and the confirmed rules. Progress carries the same round and digest plus a stage. The room revision still identifies the accepted settings. Session and attempt identify the pair.

1. A guest that can drive a loader opts in with `Guest::with_loader` before constructing the link. A setup-only guest declines load requests. After both seats are ready, the host calls `Link::begin_load`. Rules and readiness are frozen.
2. Keep calling `Link::tick` on both ends. After each tick, call `Lobby::take_load`. It yields a ticket once. Use the ticket's map and local seat. Check `load_pending` before resuming asynchronous work. A delayed callback from another session, revision, seat or round cannot complete this ticket.
3. Stage the selected content. The HPAK implementation uses [DuelLoad](../halo-sim/src/multiplayer.rs) to verify 16 KiB at a time against the preflight digest. The final step validates the tables, checks collision and finds both starts. Other adapters can report their validated identity through `finish_load`. Report read failures on the same ticket. A cached lobby digest alone cannot establish what was loaded.
4. The guest repeats its status every 500 ms. When both loads succeed the host sends BothLoaded. The guest answers Confirmed and repeats the acknowledgment. The host requires that acknowledgment before it can schedule a countdown. Prepared worlds stay at tick zero until the countdown completes.
5. Cancel with `Lobby::cancel_load(ticket.revision)` and keep servicing the link. The guest repeats cancellation until the host advances the room revision. Both players must ready up again. Each loader uses its own wrapping millisecond clock with a 30-second deadline. Refreshes do not extend that deadline. Drop staged work or the prepared world when its ticket disappears, fails or is replaced. A disconnected guest must rejoin.

[Paired transport tests](tests/portable/load.rs) cover lost requests, acknowledgments and cancellation. [Pack tests](../halo-menu/tests/mp06c_content.rs) compare installed content in memory and check both seat assignments.

## Driving a two-player round

Use `PreparedDuel::into_network` after local loading. Switch that side to `Link::tick_game` once per 30 Hz simulation step. Supply local monotonic milliseconds and a normalized `Movement`. Keep using the same link. It checks the admitted sender and the confirmed load ticket, processes up to four incoming packets per step and continues lobby refreshes during play. Discard the driver when the ticket disappears, changes or fails. Continue servicing the room with `Link::tick` after a round cancellation.

The [driver](../halo-sim/src/multiplayer/network.rs) implements a host and a guest. A host currently owns the first seat. A future dedicated server needs independent remote input queues and acknowledgment state for both seats. The portable wire format contains no MAC addresses, socket handles, local clocks or device button masks.

| HPGM v1 kind | Direction | Bytes | Meaning of tick |
| --- | --- | --- | --- |
| 1 Countdown | Host to guest | 32 | Elapsed host countdown ticks, repeated every six ticks |
| 2 Ack | Guest to host | 32 | Echo of the received countdown tick |
| 3 Input | Guest to host | 37, 42 or 47 | Newest input, followed by up to two prior samples |
| 4 Snapshot | Host to guest | 227–1,200 | Next simulation tick, last consumed input, two player records, items, active projectiles and recent effects |
| 5 ResultAck | Guest to host | 40 | Frozen tick with the two kill totals followed by the two death totals as u16 |

The 32-byte header carries four magic bytes, version and kind as single bytes, payload size as u16, then six u32 fields for session, join attempt, room revision, round, host start tick and packet tick. All multibyte fields use little endian. A movement sample has four signed axes and one flag byte. Bits 0–6 represent jump, crouch, melee, change slot, fire, reload and use in order. Bit 7 must be zero. The snapshot has a one-byte presence flag, an input tick and two 89-byte [player records](src/play.rs) in seat order, then the item state, active projectiles and effect history. Record floats are finite IEEE binary32. Sequence comparisons support wrapping ticks. A new full snapshot supersedes older snapshots.

Each player record carries 11 bytes of inventory at offsets 60–70. Byte 60 selects slot 0 or 1. Bytes 61–65 and 66–70 each carry a pack subtype (u8), magazine count (u16) and reserve count (u16). Peers validate both subtypes and the active index before updating either player. The renderer resolves the subtype through its local map pack. Model offsets and texture indices stay local.

Bit 3 of byte 40 is the reticle state. All offsets in this table are relative to the player record.

| Offset | Type | Field |
| --- | --- | --- |
| 71–72 | u16 | Confirmed shot count |
| 73–74 | u16 | Confirmed ranged hit count |
| 75 | u8 | Last fired item subtype, independent of the currently selected slot |
| 76–80 | 5 × u8 | Fire cooldown, reload timer, fire animation, hit flash and shield depletion timers in ticks |
| 81 | u8 | Frag and plasma counts in the low and high nibbles |
| 82 | u8 | Remaining overshield charge ticks |
| 83 | u8 | Prompt slot or 255 for none |
| 84–86 | 3 × u8 | Pickup notification kind, subtype and ticks remaining |
| 87–88 | u16 | Wrapping pickup notification sequence |

Shot and hit counts wrap independently and survive respawns. The host alone updates them. The guest compares each accepted snapshot with the previous one. Multiple changes within a single snapshot produce a single presentation cue per counter, without replaying missed sounds in a burst. Duplicate packets never repeat a cue. The full state carries inventory, shield, health, scores and timers even when a cue is skipped. The [item state](src/play/pickups.rs) starts with the map slot count (u8), a changed-slot mask (u32) and a drop mask (u8). A set map bit adds one u16 in ascending slot order. The high bit marks a partial stack with the remaining quantity in the lower bits. Otherwise the value counts ticks until the next spawn. Each set drop bit adds 21 bytes for position XYZ and yaw (four binary32 values) followed by an inventory slot. Slot IDs 0–31 are placements in the common verified pack order. IDs 32–39 are drops. Unset bits restore the original map item or clear a drop. No previous snapshot is needed.

The [projectile state](src/play/projectiles.rs) starts immediately after the last item. A u32 mask marks active slots 0–27. The four high bits must be zero. Each set bit adds 26 bytes in ascending slot order. Bits 0–1 of the first u16 select the kind (0 needle, 1 rocket, 2 sniper), bit 2 selects the owner (0 host, 1 guest), and bits 3–15 carry the remaining ticks. Position XYZ and velocity XYZ follow as six binary32 values. A missing bit removes the object immediately. The receiver rejects an invalid kind, timer, mask, float or length before applying any part of the snapshot.

The [impact history](src/play/effects.rs) follows the last flight. Its u16 header stores the count in the low four bits and a wrapping 12-bit sequence number for the newest event in the remaining bits. The newest event comes first and each following sequence decreases by one. The first byte of a record holds the effect kind in bits 0–4 and age in ticks in bits 5–7. Three binary32 coordinates follow. Directed effects also carry a three-component surface normal or incoming direction. Each record costs 13 or 25 bytes. No local asset identifiers cross the network.

The host retains up to 12 events aged 0–5 ticks. Each can appear in three regular snapshots. When space runs out, encoding stops before the next whole event. An empty history leaves the guest cursor unchanged. For each accepted snapshot, replay unseen records oldest first and advance only their particles to the reported age. Retain the cursor through respawn and clear it with the round. A delayed or duplicate snapshot cannot repeat an impact. Older effects can be lost during sustained congestion or when a burst exceeds the history. All player, pickup and flight state goes through first.

At 15 Hz the minimum snapshot traffic is 3,405 bytes per second with all items available, no drops, active flights or recent effects. The maximum is 18,000 bytes per second, excluding transport overhead and lobby traffic. With 32 changed placements, 8 drops and 28 active flights the 1,200-byte receive buffer still allows a single 13-byte event. The host decides proximity, ownership and respawns. A use input carries no client-selected item or quantity. The guest checks the slot count, quantities, timers, prompt references and model availability before applying the snapshot.

- The host waits three seconds and requires an echo of a beacon sent in the final second. Missing confirmation cancels the round. A guest may display zero but must wait for its first matching snapshot. Losing tick zero delays entry until the next full snapshot.
- The guest targets two ticks ahead. At eight outstanding ticks it repeats the last bundle and retains a pending press for each action until space opens. The host accepts the first sample for each tick in a 16-tick window. It holds only movement axes and crouch through two gaps and then goes neutral. Fire is sampled each tick. Missing inputs never extend fire or repeat reload or use.
- The host simulates at 30 Hz and sends snapshots at 15 Hz. Read the authoritative copy through `world()`. Use `presentation(seat, now)` for the guest's local collision replay and remote interpolation. The renderer must avoid writing these poses back into the world. Only a confirmed change to the local player's equipment starts a first-person transition. The guest advances the animation at 30 Hz between snapshots. Respawn resets it to the new loadout. Use `presentation_projectile(index, now)` for a render-only copy of a live flight. The guest interpolates only across consecutive snapshots with the same owner, type, slot and expiry. Gaps and replacements take the new position immediately. Only the host resolves collisions and counts hits. Impacts that finish between updates can still generate sparks, marks and spatial audio on the guest. These effects do not run another collision query or apply damage.
- Check `connection_slow(now)` for a warning after 1.5 seconds without fresh gameplay traffic. Five seconds of silence aborts the round even if lobby packets still arrive. The [paired replay](../halo-menu/tests/mp06/play.rs) uses in-memory datagrams and the two installed maps. It does not measure WLAN latency or PSP frame time.


## Finishing a round and playing again

The host updates both individual scores through the game simulation. A snapshot reaching the agreed score limit ends play immediately, including on an odd tick. There must be exactly one winner and the opposing death counts must cover the credited kills. The final snapshot includes the same motion and animation fields as every other snapshot. Receiving it twice cannot award another point.

Continue calling `Link::tick_game` through `PlayPhase::Results`. Every 200 ms the host repeats the final snapshot and the guest echoes the exact tick, kills and deaths for that round. The normal five-second deadline still applies. Read `NetworkDuel::result` for the frozen scoreboard. Check `Lobby::load_failure` for interruption. Do not infer mutual confirmation from the local scoreboard alone.

After a matching echo the host advances the room revision and clears readiness. The guest waits for this new room state. As each ticket disappears, discard its driver, resume `Link::tick` and use `Lobby::last_result` for the previous scoreboard. Both participants must explicitly ready up before the host can call `begin_load` again. Loading clears the old scoreboard and assigns a fresh round number. The same transport, admission and map rules can be retained. A changed rule set or departing guest clears the result.
