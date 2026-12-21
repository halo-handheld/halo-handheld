"""Optional loopback-only delay and loss for the two dedicated PPSSPP clients."""
from collections import deque
from contextlib import contextmanager, ExitStack
from random import Random
from select import select
import socket
from threading import Event, Thread
from time import monotonic


@contextmanager
def routes(address, delays, loss, *, play_delays=None, runner_burst=False, lose_result_ack=False,
           pause_list=None):
    if not runner_burst and play_delays is None and not any(delays) and not loss and not lose_result_ack and pause_list is None:
        yield [address] * len(delays)
        return
    host, port = address.split(':')
    if host != '127.0.0.1':
        raise ValueError('WAN simulation requires the local dedicated server')
    server = (host, int(port))
    stop = Event()
    burst_complete = Event()
    errors = []
    switched = [False] * len(delays)
    lost_acks = [False] * len(delays)

    def forward(sock, role, delay):
        # Each player needs a stable upstream endpoint. On rejoin PPSSPP
        # can change its own source port. Keep queued replies on the old port.
        client = None
        burst = 0
        queue = deque()
        random = [Random(27400 + 2 * role + direction) for direction in (0, 1)]
        total, dropped = [0, 0], [0, 0]
        try:
            while not stop.is_set():
                while queue and queue[0][0] <= monotonic():
                    _, payload, target = queue.popleft()
                    sock.sendto(payload, target)
                timeout = min(.05, max(0, queue[0][0] - monotonic())) if queue else .05
                if not select([sock], [], [], timeout)[0]:
                    continue
                payload, source = sock.recvfrom(65535)
                downstream = source == server
                if not downstream:
                    client = source
                target = client if downstream else server
                if target is None:
                    continue
                total[downstream] += 1
                # Recovery checks need to remain in the room browser. A single
                # advertised room autojoins immediately, bypassing refresh.
                if pause_list is not None and downstream and payload.startswith(b'HLRY\x01\x82'):
                    if pause_list.is_set():
                        dropped[downstream] += 1
                        continue
                    # Valid zero-room reply, as sent by a full dedicated server.
                    payload = payload[:6] + b'\x00'
                # The first HPGM arena snapshot at/after tick 60 changes the rest of
                # the run, including the rematch. Preserve FIFO on a delay drop.
                if (play_delays is not None and downstream and not switched[role]
                        and payload[14:20] == b'HPGM\x01\x08'
                        and int.from_bytes(payload[42:46], 'little') >= 60):
                    switched[role] = True
                    delay = play_delays[role]
                    print(f'[wan] player={role+1} changed RTT to {delay}ms', flush=True)
                # HLRY data has a 14-byte envelope. HPGM v1 type 9 is an
                # ArenaResultAck. Exercise each real client's retry independently.
                if (lose_result_ack and not downstream and not lost_acks[role]
                        and payload[14:20] == b'HPGM\x01\x09'):
                    lost_acks[role] = True
                    dropped[downstream] += 1
                    print(f'[wan] Dropped first result acknowledgment from player {role+1}', flush=True)
                    continue
                # First nonzero forward axis in the runner's newest 6-byte
                # sample. Outlast the three-packet history and held axes.
                if (runner_burst and role == 1 and not downstream and burst < 6
                        and payload[14:20] == b'HPGM\x01\x03' and len(payload) >= 52
                        and (burst or payload[46])):
                    burst += 1
                    dropped[downstream] += 1
                    if burst == 6:
                        burst_complete.set()
                        print('[wan] Dropped six consecutive runner inputs', flush=True)
                    continue
                if random[downstream].randrange(100) < loss:
                    dropped[downstream] += 1
                    continue
                queue.append((monotonic() + delay / 2000, payload, target))
        except Exception as exc:
            errors.append(exc)
            stop.set()
        finally:
            print(f'[wan] player={role+1} added RTT={delay}ms sent/received={total} dropped={dropped}')

    with ExitStack() as stack:
        endpoints = []
        threads = []
        for role, delay in enumerate(delays):
            sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
            sock.bind((host, 0))
            endpoints.append(f'{host}:{sock.getsockname()[1]}')
            threads.append(Thread(target=forward, args=(sock, role, delay)))
        for thread in threads:
            thread.start()
        try:
            yield endpoints
        finally:
            stop.set()
            for thread in threads:
                thread.join()
        if errors:
            raise errors[0]
        if runner_burst and not burst_complete.is_set():
            raise SystemExit('Did not see six runner input packets')
        if play_delays is not None and not all(switched):
            raise SystemExit('Did not observe the RTT change for both clients')
        if lose_result_ack and not all(lost_acks):
            raise SystemExit('Did not observe both result acknowledgments')
