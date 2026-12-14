# Handheld multiplayer adapters

`halo-net` is a safe, allocation-free Rust library. It depends on the common pack format for game enums and stable map IDs. It has no platform SDK, input, renderer, clock or filesystem dependency.

| Boundary | Responsibility |
| --- | --- |
| [Lobby](src/lobby.rs) | One authoritative room, two human seats, rules, readiness, launch gate and revision |
| [Content](src/lobby/content.rs) | Typed map identities, map-indexed digests and negotiated capabilities |
| [Protocol](src/lobby/protocol.rs) | Versioned little-endian messages, host admission, guest confirmation and expiration |
| [Transport](src/transport.rs) | Nonblocking datagrams, bounded receive work, scheduling and cancellation |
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
