"""Two standard PPSSPP controllers, one rated Battle Creek crossing lane."""
import time
from concurrent.futures import ThreadPoolExecutor


def run(sticks, sockets, request, snap, runner_burst):
    root = sticks[0].parent
    path = root / 'server.log'
    deadline = time.monotonic() + 12
    while 'Cross 90 ' not in path.read_text():
        if time.monotonic() > deadline:
            raise SystemExit(f'Crossing did not start. See {path}')
        time.sleep(.05)

    def press(index, button, frames):
        request(sockets[index], 'input.buttons.press', button=button, duration=frames)

    # Start 9 faces across the path of start 21. Keep the reticle fixed and
    # walk through it in both directions. No server-side input replacement.
    # Each debugger waits for its own press to finish. Issue both together
    # and avoid pausing either emulator for screenshots while measuring.
    with ThreadPoolExecutor(max_workers=2) as pool:
        for button in ['triangle', 'cross'] * 3:
            started = time.monotonic()
            movement = pool.submit(press, 1, button, 28)
            fire = pool.submit(press, 0, 'rtrigger', 28)
            movement.result()
            fire.result()
            time.sleep(max(.08, .55 - (time.monotonic() - started)))
    time.sleep(1.1)
    snap('after_crossing')
    for i in (0, 1):
        press(i, 'start', 6)
    traces = [stick / 'PSP/GAME/HALO/crossing.bin' for stick in sticks]
    time.sleep(.8)
    if not all(p.is_file() and p.stat().st_size for p in traces):
        raise SystemExit(f'Missing crossing trace. See {root}')
    verify(root, traces, runner_burst)


def verify(root, traces, runner_burst):
    import csv
    import math
    import re
    import struct
    from collections import namedtuple

    # See duel_trace.rs. The cursor is the tick AFTER the newest scheduled
    # input. A server row is also the state AFTER applying tick (row - 1).
    Frame = namedtuple('Frame', 'tick cursor local yaw remote corrected_tick corrected fired hits')
    State = namedtuple('State', 'target fired hits deaths')

    def read(path):
        frames = []
        for row in struct.iter_unpack('<II7fI3fII', path.read_bytes()):
            frames.append(Frame(*row[:2], row[2:5], row[5], row[6:9], row[9], row[10:13], *row[13:]))
        return frames

    shooter, runner = map(read, traces)
    log = (root / 'server.log').read_text()
    match = re.search(r'Dedicated rewind ticks=\[(\d+), (\d+)\]', log)
    if not match or 'Match stopped' in log or 'Round cancelled' in log:
        raise SystemExit('Interrupted crossing match')
    age = int(match[1])
    if not 1 <= age <= 4:
        raise SystemExit(f'Unexpected server rewind {age}')
    states = {}
    for line in log.splitlines():
        if line.startswith('Cross '):
            _, tick, x, y, z, fired, hits, deaths = line.split()
            states[int(tick)] = State(tuple(map(float, [x, y, z])), int(fired), int(hits), int(deaths))
    if not states or min(states) != 0 or len(states) != max(states) + 1:
        raise SystemExit('Incomplete crossing server trace')

    # When a packet contains input history, only its first submission carries
    # a fresh view. Compare each shot with the last frame before that input.
    views = {}
    for previous, frame in zip(shooter, shooter[1:]):
        if frame.cursor != previous.cursor:
            views.setdefault(frame.cursor, previous)

    def lateral(view, pos):
        return ((pos[0] - view.local[0]) * math.sin(view.yaw)
                - (pos[1] - view.local[1]) * math.cos(view.yaw))

    shots = []
    moving_hits = 0
    for tick, state in states.items():
        if not tick or state.fired == states[tick - 1].fired:
            continue
        # Include the killing shot but exclude later rounds fired into a
        # corpse or a different spawn from the crossing measurements.
        if states[tick - 1].deaths:
            break
        if tick not in views:
            raise SystemExit(f'No client view for shot at {tick - 1}')
        view = views[tick]
        live = states[tick - 1].target
        old = states[tick - 1 - age].target
        hit = state.hits > states[tick - 1].hits
        moving = math.dist(old, states[tick - 2 - age].target) > .01
        if hit and moving:
            moving_hits += 1
        shots.append([tick - 1, view.tick, int(moving), int(hit), lateral(view, view.remote),
                      lateral(view, live), lateral(view, old), math.dist(view.remote, live),
                      math.dist(view.remote, old)])
    with (root / 'crossing-shots.csv').open('w', newline='') as out:
        writer = csv.writer(out)
        writer.writerow(['input_tick', 'view_snapshot', 'moving', 'hit', 'view_lateral',
                         'live_lateral', 'rewound_lateral', 'live_error', 'rewound_error'])
        writer.writerows(shots)
    final = states[max(states)]
    if len(shots) < 10 or moving_hits == 0 or not any(row[3] == 0 for row in shots):
        raise SystemExit(f'Expected hits on moving target and misses. Shots={len(shots)}, moving hits={moving_hits}')
    if (shooter[-1].fired, shooter[-1].hits) != (final.fired, final.hits):
        raise SystemExit(f'Shooter did not confirm server totals {final}')

    # Reconciliation at an identical prediction cursor isolates corrections
    # from the motion caused by each frame's new controls.
    changes = []
    first, last = shots[0][0], shots[-1][0]
    for prev, cur in zip(runner, runner[1:]):
        if not first <= prev.cursor <= last or states[prev.cursor].deaths:
            continue
        if cur.tick != prev.tick and cur.corrected_tick == prev.cursor:
            changes.append((prev.cursor, cur.tick, math.dist(prev.local, cur.corrected)))
    with (root / 'crossing-corrections.csv').open('w', newline='') as out:
        writer = csv.writer(out)
        writer.writerow(['prediction_tick', 'new_snapshot', 'correction_wu'])
        writer.writerows(changes)
    if len(changes) < 10:
        raise SystemExit('Not enough same-tick corrections to measure')
    offsets = [lateral(v, v.remote) for v in shooter if first <= v.cursor <= last]
    if not min(offsets) < -.1 < .1 < max(offsets):
        raise SystemExit('Target did not cross the reticle')
    errors = sorted(d for _, _, d in changes)
    moving_shots = [row for row in shots if row[2]]
    live_error, old_error = [sum(row[i] for row in moving_shots) / len(moving_shots) for i in (7, 8)]
    print(f'[crossing] {final.hits}/{final.fired} hits confirmed by shooter, {moving_hits}/{len(moving_shots)} on moving target')
    print(f'[crossing] Moving target mean view error, live and rewound: {live_error:.4f} / {old_error:.4f} wu')
    print(f'[crossing] {len(errors)} runner corrections, p95={errors[math.ceil(len(errors)*.95)-1]:.4f}, max={max(errors):.4f} wu')
    if runner_burst and max(errors) < .01:
        raise SystemExit('Forced input burst did not produce a measurable correction')
    print('[crossing] Reports and screenshots in', root)
