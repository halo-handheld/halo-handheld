"""Optional loopback-only delay and loss for the two dedicated PPSSPP clients."""
from collections import deque
from contextlib import contextmanager, ExitStack
from random import Random
from select import select
import socket
from threading import Event, Thread
from time import monotonic


@contextmanager
def routes(address, delays, loss, *, lose_result_ack=False):
    if not any(delays) and not loss and not lose_result_ack:
        yield [address] * len(delays)
        return
    host, port = address.split(':')
    if host != '127.0.0.1':
        raise ValueError('WAN simulation requires the local dedicated server')
    server = (host, int(port))
    stop = Event()
    errors = []
    lost_acks = [False] * len(delays)

    def forward(sock, role, delay):
        # Each player needs a stable upstream endpoint. On rejoin PPSSPP
        # can change its own source port. Keep queued replies on the old port.
        client = None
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
                # HLRY data has a 14-byte envelope. HPGM v1 type 5 is a
                # ResultAck. Exercise each real client's retry independently.
                if (lose_result_ack and not downstream and not lost_acks[role]
                        and payload[14:20] == b'HPGM\x01\x05'):
                    lost_acks[role] = True
                    dropped[downstream] += 1
                    print(f'[wan] Dropped first result acknowledgment from player {role+1}', flush=True)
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
        if lose_result_ack and not all(lost_acks):
            raise SystemExit('Did not observe both result acknowledgments')
