"""Private, reproducible PPSSPP memory sticks. Invoked by tools/dev.py pair."""
import argparse
import hashlib
import os
import re
from pathlib import Path
import shutil
import socket
import subprocess
import time


def detect_lan_ip():
    for iface in ('en0', 'en1'):
        res = subprocess.run(['ipconfig', 'getifaddr', iface], capture_output=True, text=True)
        ip = res.stdout.strip()
        if res.returncode == 0 and ip:
            return ip
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(('8.8.8.8', 80))
            return s.getsockname()[0]
    except OSError:
        raise SystemExit('Could not detect Mac LAN IP. Pass --ip <your-mac-ip>.')


def pair(args, repo, installed, emulator, check_temp, build, cook, probe):
    root = Path(repo) / 'target' / 'ppsspp-pair'
    sticks = [root / name for name in ('host', 'guest')]
    title = 'CROSSING' if args.action.startswith('crossing-') else 'HALO'
    games = [stick / 'PSP/GAME' / title for stick in sticks]
    if args.action == 'finish-clip':
        finish_clip(root)
        return
    if args.action in ('prepare', 'build', 'crossing-build', 'crossing-check'):
        build(args, games[0])
        games[1].mkdir(parents=True, exist_ok=True)
        shutil.copy2(games[0] / 'EBOOT.PBP', games[1])
        if args.action.startswith('crossing-'):
            if args.action == 'crossing-check':
                check_temp()
                dedicated_pair(args, repo, sticks, emulator)
            return
        if args.action == 'build':
            return
        source = Path(installed) / 'packs'
        packs = games[0] / 'packs'
        shutil.copytree(source / 'ui', packs / 'ui', dirs_exist_ok=True)
        for code in ('beavercreek', 'bloodgulch', 'hangemhigh', 'chillout', 'wizard', 'damnation'):
            shutil.copytree(source / code, packs / code, dirs_exist_ok=True)
            cook(argparse.Namespace(map=code, bsp=0, props=False, shared=True,
                                    scripts=False, all=False), games[0])
        shutil.copytree(packs, games[1] / 'packs', dirs_exist_ok=True)
        print('[pair] Both private copies prepared at', root)
        return
    if args.action == 'probe':
        probe(args)
        pbp = Path(repo) / 'tools/adhoc-probe/target/mipsel-sony-psp/release/EBOOT.PBP'
        for stick in sticks:
            path = stick / 'PSP/GAME/LINKCHECK'
            path.mkdir(parents=True, exist_ok=True)
            shutil.copy2(pbp, path)
    if args.action == 'directory-check':
        check_temp()
        directory_check(args, repo, games[0], root / 'directory', emulator)
        return
    if args.action == 'recovery-check':
        from threading import Event
        check_temp()
        args.pause_list = Event()
        stick = root / 'recovery'
        game = stick / 'PSP/GAME/HALO'
        game.mkdir(parents=True, exist_ok=True)
        shutil.copy2(games[0] / 'EBOOT.PBP', game)
        for code in ('ui', args.map):
            shutil.copytree(games[0] / 'packs' / code, game / 'packs' / code, dirs_exist_ok=True)
        (game / 'mp_trace.txt').unlink(missing_ok=True)
        dedicated_pair(args, repo, [stick], emulator)
        return
    if args.action in ('keyboard-check', 'armor-check'):
        check_temp()
        stick = root / ('armor-test' if args.action == 'armor-check' else 'keyboard')
        game = stick / 'PSP/GAME/HALO'
        game.mkdir(parents=True, exist_ok=True)
        shutil.copy2(games[0] / 'EBOOT.PBP', game)
        # Saving an endpoint requires a playable map at network preflight.
        for code in ('ui', 'beavercreek'):
            shutil.copytree(games[0] / 'packs' / code, game / 'packs' / code, dirs_exist_ok=True)
        # All writes stay on a disposable stick. Even the edited endpoint is loopback.
        profile = game / 'profile.bin'
        endpoint = game / 'server.txt'
        profile.unlink(missing_ok=True)
        endpoint.write_text('127.0.0.2:27400\n0\n')
        launch(args, [stick], emulator, dedicated=True)
        if args.action == 'armor-check':
            data = profile.read_bytes() if profile.exists() else b''
            if len(data) != 27 or data[19:23] != bytes([9, 0x18, 2, 0x28]):
                raise SystemExit(f'Unexpected armor selection {data.hex()}')
            return
        if not profile.exists() or profile.read_bytes()[5:11] != b'HOST1\0':
            raise SystemExit('Keyboard did not commit the edited player name.')
        if endpoint.read_text().splitlines() != ['127.0.0.1:27401', '0']:
            raise SystemExit('Keyboard did not commit the edited server address and port.')
        print('[pair] Keyboard saved the player name, IPv4 address and port.')
        return
    if args.action == 'lan':
        launch_lan(args, sticks[0], emulator)
        return
    if args.action == 'online':
        launch_online(args, repo, sticks[0], emulator)
        return
    if args.action in ('dedicated', 'server-check', 'finish-check', 'server-lan'):
        check_temp()
        dedicated_pair(args, repo, sticks[:1] if args.action == 'server-lan' else sticks, emulator)
        return
    if args.action == 'relay-check':
        check_temp()
        launch_relay_check(args, repo, sticks, emulator)
        return
    check_temp()
    launch(args, sticks, emulator)


def ensure_relay_binary(repo):
    bin_path = Path(repo) / 'target' / 'release' / 'halo-relay'
    if not bin_path.is_file():
        env = dict(os.environ, CARGO_BUILD_JOBS='1', CARGO_NET_OFFLINE='true')
        cargo_bin = os.path.expanduser('~/.cargo/bin')
        if cargo_bin not in env.get('PATH', ''):
            env['PATH'] = f"{cargo_bin}:{env.get('PATH', '')}"
        subprocess.run(
            ['cargo', 'build', '--release', '-p', 'halo-relay'],
            cwd=repo,
            env=env,
            check=True,
        )
    return bin_path


def configure(stick, role, lan_ip=None, online=False):
    # Create only files in the pair's private memory sticks. Never reuse
    # installed saves, plugins, debugger settings or an external server.
    system = stick / 'PSP/SYSTEM'
    system.mkdir(parents=True, exist_ok=True)
    if online and role is None:
        win_x, win_y, win_w, win_h = 80, 90, 960, 544
        nick = 'MacPPSSPP'
        mac = '02:48:41:4c:4f:10'
        net_block = """EnableWlan = True
EnableAdhocServer = False
proAdhocServer = localhost
PortOffset = 0
AdhocServerRelayMode = 0
AdhocUseUdp = False
EnableUPnP = False"""
    elif online:
        win_x, win_y, win_w, win_h = 50 + role * 500, 110, 480, 272
        nick = 'Host' if role == 0 else 'Guest'
        mac = f'02:48:41:4c:4f:0{role + 1}'
        net_block = """EnableWlan = True
EnableAdhocServer = False
proAdhocServer = localhost
PortOffset = 0
AdhocServerRelayMode = 0
AdhocUseUdp = False
EnableUPnP = False"""
    elif lan_ip:
        win_x, win_y, win_w, win_h = 80, 90, 960, 544
        nick = 'MacPPSSPP'
        mac = '02:48:41:4c:4f:10'
        net_block = f"""EnableWlan = True
EnableAdhocServer = True
proAdhocServer = {lan_ip}
PortOffset = 0
AdhocServerRelayMode = 1
AdhocUseUdp = False
EnableUPnP = False"""
    else:
        win_x, win_y, win_w, win_h = 50 + role * 500, 110, 480, 272
        nick = 'Host' if role == 0 else 'Guest'
        mac = f'02:48:41:4c:4f:0{role + 1}'
        net_block = f"""EnableWlan = True
EnableAdhocServer = {role == 0}
proAdhocServer = localhost
PortOffset = 10000
AdhocServerRelayMode = 1
AdhocUseUdp = False
EnableUPnP = False"""
    (system / 'ppsspp.ini').write_text(f"""[General]
FirstRun = False
CheckForNewVersion = False
EnablePlugins = False
Enable Logging = True
RemoteDebuggerLocal = True
PauseOnLostFocus = False
PauseWhenMinimized = False
WindowX = {win_x}
WindowY = {win_y}
WindowWidth = {win_w}
WindowHeight = {win_h}
[Sound]
MuteOnLostFocus = {not bool(lan_ip or (online and role is None))}
[Control]
ShowTouchControls = False
[SystemParam]
PSPModel = 1
NickName = {nick}
MacAddress = {mac}
WlanAdhocChannel = 0
[Network]
{net_block}
""", encoding='utf-8-sig')
    controls = system / 'controls.ini'
    if not controls.exists():
        shutil.copy2(Path(__file__).with_name('ppsspp_pc_controls.ini'), controls)


def set_relay_txt(stick, value):
    path = stick / 'PSP/GAME/HALO/relay.txt'
    if value is None:
        if path.exists():
            path.unlink()
    else:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value + '\n', encoding='ascii')


def launch_online(args, repo, stick, emulator):
    lan_ip = getattr(args, 'ip', None) or detect_lan_ip()
    port = getattr(args, 'port', 27400) or 27400
    relay_bin = ensure_relay_binary(repo)
    configure(stick, None, online=True)
    pbp = stick / 'PSP/GAME/HALO/EBOOT.PBP'
    if not pbp.is_file():
        raise SystemExit('Run python3 tools/dev.py pair prepare first.')
    set_relay_txt(stick, f'127.0.0.1:{port}')
    sha = hashlib.sha256(pbp.read_bytes()).hexdigest()[:16]
    log = stick / 'online_emulator.log'
    log.write_text('')
    relay_log = stick / 'halo_relay.log'
    relay_log.write_text('')
    print(f'[pair:online] Dedicated Rust UDP Relay : {lan_ip}:{port} (UDP, no atpro.prx!)', flush=True)
    print(f'[pair:online] Real PSP relay.txt       : {lan_ip}:{port}', flush=True)
    print(f'[pair:online] Duel EBOOT.PBP SHA256    : {sha}... ({pbp})', flush=True)
    print(f'[pair:online] Relay log                : {relay_log}', flush=True)
    relay_f = relay_log.open('w')
    relay_proc = subprocess.Popen(
        [str(relay_bin), '--bind', f'0.0.0.0:{port}'],
        cwd=repo,
        stdout=relay_f,
        stderr=subprocess.STDOUT,
    )
    time.sleep(0.25)
    if relay_proc.poll() is not None:
        relay_f.close()
        raise SystemExit(f'halo-relay failed to start (port {port} in use? Check {relay_log})')
    command = [
        emulator,
        '--memstick=' + str(stick),
        '--windowed',
        '--xres=960', '--yres=544',
        '--no-recent', '--no-save-config',
        '--skip-logo', '--pause-menu-exit', '--escape-exit',
        '--loglevel=4',
        '--log=' + str(log),
        str(pbp),
    ]
    env = dict(os.environ, XDG_CONFIG_HOME=str(stick / 'config'))
    with (stick / 'online_console.log').open('w') as out:
        proc = subprocess.Popen(command, cwd=stick, env=env, stdout=out, stderr=subprocess.STDOUT)
    print(f'[pair:online] halo-relay PID={relay_proc.pid} PPSSPP PID={proc.pid}', flush=True)
    try:
        proc.wait()
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        if relay_proc.poll() is None:
            relay_proc.terminate()
            try:
                relay_proc.wait(3)
            except subprocess.TimeoutExpired:
                relay_proc.kill()
                relay_proc.wait()
        relay_f.close()
        set_relay_txt(stick, None)


def launch_relay_check(args, repo, sticks, emulator):
    port = getattr(args, 'port', None) or 27401
    relay_bin = ensure_relay_binary(repo)
    relay_log = sticks[0].parent / 'relay_check.log'
    relay_log.write_text('')
    relay_f = relay_log.open('w')
    relay_proc = subprocess.Popen(
        [str(relay_bin), '--bind', f'127.0.0.1:{port}'],
        cwd=repo,
        stdout=relay_f,
        stderr=subprocess.STDOUT,
    )
    time.sleep(0.25)
    if relay_proc.poll() is not None:
        relay_f.close()
        raise SystemExit(f'halo-relay failed to start on 127.0.0.1:{port}. Check {relay_log}')
    processes = []
    sockets = []
    try:
        for role, stick in enumerate(sticks):
            configure(stick, role, online=True)
            set_relay_txt(stick, f'127.0.0.1:{port}')
            pbp = stick / 'PSP/GAME/HALO/EBOOT.PBP'
            if not pbp.is_file():
                raise SystemExit('Run python3 tools/dev.py pair prepare first.')
            log = stick / 'relay_emulator.log'
            log.write_text('')
            command = [
                emulator, '--memstick=' + str(stick), '--windowed',
                '--xres=480', '--yres=272', '--no-recent', '--no-save-config',
                '--skip-logo', '--pause-menu-exit', '--escape-exit',
                '--debugger=' + str(19420 + role), '--loglevel=4',
                '--log=' + str(log),
                str(pbp),
            ]
            env = dict(os.environ, XDG_CONFIG_HOME=str(stick / 'config'))
            with (stick / 'relay_console.log').open('w') as out:
                proc = subprocess.Popen(command, cwd=stick, env=env, stdout=out, stderr=subprocess.STDOUT)
            processes.append(proc)
            print('[pair:relay-check]', stick.name, proc.pid, log, flush=True)
            sockets.append(connect(19420 + role, proc))
            if proc.poll() is not None:
                raise SystemExit(f'Check {stick / "relay_console.log"}')
        check(args, sticks, sockets, prefix='relay_')
    finally:
        for ws in sockets:
            ws.close()
        for proc in processes:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(4)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
        if relay_proc.poll() is None:
            relay_proc.terminate()
            try:
                relay_proc.wait(3)
            except subprocess.TimeoutExpired:
                relay_proc.kill()
                relay_proc.wait()
        relay_f.close()
        for stick in sticks:
            set_relay_txt(stick, None)


def launch_lan(args, stick, emulator):
    lan_ip = getattr(args, 'ip', None) or detect_lan_ip()
    configure(stick, 0, lan_ip=lan_ip)
    set_relay_txt(stick, None)
    pbp = stick / 'PSP/GAME/HALO/EBOOT.PBP'
    if not pbp.is_file():
        raise SystemExit('Run python3 tools/dev.py pair prepare first.')
    sha = hashlib.sha256(pbp.read_bytes()).hexdigest()[:16]
    log = stick / 'lan_emulator.log'
    log.write_text('')
    print(f'[pair:lan] Mac PRO Ad Hoc Server IP : {lan_ip} (TCP port 27312, PortOffset=0)', flush=True)
    print(f'[pair:lan] Real PSP server.txt      : {lan_ip}', flush=True)
    print(f'[pair:lan] Duel EBOOT.PBP SHA256    : {sha}... ({pbp})', flush=True)
    command = [
        emulator,
        '--memstick=' + str(stick),
        '--windowed',
        '--xres=960', '--yres=544',
        '--no-recent', '--no-save-config',
        '--skip-logo', '--pause-menu-exit', '--escape-exit',
        '--port-offset=0',
        '--loglevel=4',
        '--log=' + str(log),
        str(pbp),
    ]
    env = dict(os.environ, XDG_CONFIG_HOME=str(stick / 'config'))
    with (stick / 'lan_console.log').open('w') as out:
        proc = subprocess.Popen(command, cwd=stick, env=env, stdout=out, stderr=subprocess.STDOUT)
    print(f'[pair:lan] PPSSPP PID={proc.pid} log={log}', flush=True)
    try:
        proc.wait()
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def verify_dedicated(path, check_recovery):
    log = path.read_text()
    rounds = re.split(r'^Countdown(?: \([^\n]+\))?$', log, flags=re.M)[1:]
    if len(rounds) != 2 or 'Round cancelled' in log or 'Left seat' not in rounds[0]:
        raise SystemExit(f'Expected a clean quit, rejoin and live rematch. See {path}')
    # The first client must leave and reclaim its own slot under the same
    # callsign. Both emulators share an IP, so the address tag cannot tell.
    events = re.findall(r'^\[STATS\] (join|leave) seat=(\d+) .*? name="(.*)"$', log, re.M)
    if ([kind for kind, _, _ in events] != ['join', 'join', 'leave', 'join']
            or events[2][1:] != events[3][1:]
            or events[2][1:] not in [event[1:] for event in events[:2]]):
        raise SystemExit(f'Unexpected player identity during quit and rejoin. See {path}')
    for index, match in enumerate(rounds, 1):
        rows = re.findall(r'Playing tick=(\d+) (?:pings=\[[^\]\n]*\] )?fired=(\d+),(\d+) (?:applied|inputs)=\[(\d+), (\d+)\]', match)
        if not rows or int(rows[-1][0]) < 90:
            raise SystemExit(f'Round {index} did not reach tick 90. See {path}')
        tick, shots_a, shots_b, a, b = map(int, rows[-1])
        print(f'[pair] Round {index} applied inputs at tick {tick}: {a/tick:.1%}, {b/tick:.1%}')
        if min(a, b) * 4 < tick * 3:
            raise SystemExit(f'Round {index} applied inputs on fewer than 75% of ticks. See {path}')
        if check_recovery and index == 1:
            # Allow two seconds after switching, then measure a fresh four
            # seconds, excluding the initial low-latency part of the match.
            counts = {int(row[0]): tuple(map(int, row[-2:])) for row in rows}
            if not {120, 240} <= counts.keys():
                raise SystemExit(f'Missing recovery samples. See {path}')
            recovered = [end - start for start, end in zip(counts[120], counts[240])]
            print(f'[pair] After delay change, applied {recovered} inputs over 120 ticks')
            if min(recovered) * 4 < 120 * 3:
                raise SystemExit(f'Input delivery failed to recover. See {path}')
        if index == 1 and not (shots_a and shots_b):
            raise SystemExit(f'Both players must fire in round one. See {path}')


def directory_check(args, repo, source, stick, emulator):
    """Isolated master + 3 listings + 1 direct-only server. No LAN broadcast."""
    from contextlib import ExitStack
    game = stick / 'PSP/GAME/HALO'
    game.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source / 'EBOOT.PBP', game)
    maps = ['beavercreek', 'bloodgulch', 'hangemhigh', 'chillout', 'wizard', 'damnation']
    for code in ['ui', *maps]:
        shutil.copytree(source / 'packs' / code, game / 'packs' / code, dirs_exist_ok=True)
    for file in ('relay.txt', 'server.txt', 'favorites.txt', 'mp_trace.txt'):
        (game / file).unlink(missing_ok=True)
    with ExitStack() as stack:
        reservations = [stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM)) for _ in range(5)]
        for sock in reservations:
            sock.bind(('127.0.0.1', 0))
        master, *servers = sorted(sock.getsockname()[1] for sock in reservations)
    address = f'127.0.0.1:{master}'
    (game / 'master.txt').write_text(address)
    (game / 'discovery.txt').write_text('unicast')
    processes = []
    with (stick / 'services.log').open('w') as out:
        def start(binary, *options):
            processes.append(subprocess.Popen(['target/release/' + binary, *options], cwd=repo,
                                              stdout=out, stderr=subprocess.STDOUT))
        try:
            start('halo-directory', '--bind', address)
            time.sleep(.3)
            for i, (name, region, extra) in enumerate([
                ('East Coast', 'us-east', []),
                ('Pacific Team', 'us-west', ['--mode', 'team']),
                ('Euro Classic', 'eu-west', ['--require-version', 'ALPHA:1.0.1']),
                ('Direct Only', 'lan', ['--no-discovery']),
            ]):
                start('halo-server', '--bind', f'127.0.0.1:{servers[i]}', '--master', address,
                      '--name', name, '--region', region, '--map', maps[i % 3], *extra)
            time.sleep(.9)
            log = (stick / 'services.log').read_text()
            if any(p.poll() is not None for p in processes) or log.count('Listed ') != 3 or 'Listed DIRECT ONLY' in log:
                raise SystemExit('Expected three registered game servers.\n' + log)
            args.directory_off = False
            args.first_address = f'127.0.0.1:{servers[0]}'
            launch(args, [stick], emulator, dedicated=True)
            (game / 'discovery.txt').write_text('off')
            (game / 'server.txt').write_text(f'127.0.0.1:{servers[3]}')
            (game / 'mp_trace.txt').unlink(missing_ok=True)
            args.directory_off = True
            launch(args, [stick], emulator, dedicated=True)
            print('[directory] Three regions, favorites, listing selection, off switch and direct IP passed.')
        finally:
            for proc in processes:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait()


def dedicated_pair(args, repo, sticks, emulator):
    path = (sticks[0] if args.action == 'recovery-check' else sticks[0].parent) / 'server.log'
    files = [stick / 'PSP/GAME/HALO/server.txt' for stick in sticks]
    if any(not f.with_name('EBOOT.PBP').exists() for f in files):
        raise SystemExit('Run python3 tools/dev.py pair prepare first.')
    backups = [f.read_bytes() if f.exists() else None for f in files]
    ip = (args.ip or detect_lan_ip()) if args.action == 'server-lan' else '127.0.0.1'
    address = f'{ip}:{args.port}'
    with path.open('w') as out:
        command = ['target/release/halo-server', '--bind', address, '--map', args.map]
        if args.action == 'server-check':
            command += ['--countdown-secs', '0']
            if args.team:
                command += ['--mode', 'team']
        env = os.environ.copy()
        if args.action in ('finish-check', 'crossing-check'):
            command = [args.test_server, '--ignored', '--exact', 'match_check::live_pair', '--nocapture']
            env.pop('HALO_PAIR_CROSSING', None)
            if args.action == 'crossing-check':
                env['HALO_PAIR_CROSSING'] = '1'
                for f in files:
                    f.with_name('crossing.bin').unlink(missing_ok=True)
            env.update(HALO_PAIR_PORT=str(args.port), RUST_MIN_STACK=str(16 << 20))
        proc = subprocess.Popen(command, env=env, cwd=repo, stdout=out, stderr=subprocess.STDOUT)
        try:
            time.sleep(.5)
            if proc.poll() is not None:
                raise SystemExit(path.read_text())
            print(f'[server] {address}  {args.map}  Join via Multiplayer > Dedicated Server', flush=True)
            from pair_wan import routes
            with routes(address, args.rtt_ms[:len(files)], args.loss_pct,
                        play_delays=args.play_rtt_ms, runner_burst=args.runner_burst,
                        lose_result_ack=args.action == 'finish-check',
                        pause_list=getattr(args, 'pause_list', None)) as endpoints:
                for f, endpoint in zip(files, endpoints):
                    f.write_text(endpoint + '\n0\n', encoding='ascii')
                # Automated matches must use the isolated loopback endpoints,
                # even when the client opens the public browser by default.
                if args.action in ('server-check', 'finish-check', 'crossing-check', 'recovery-check'):
                    for f in files.copy():
                        switch = f.with_name('discovery.txt')
                        backups.append(switch.read_bytes() if switch.exists() else None)
                        files.append(switch)
                        switch.write_text('off')
                launch(args, sticks, emulator, dedicated=True)
            if args.action == 'server-check':
                verify_dedicated(path, args.play_rtt_ms is not None)
                print('[pair] Dedicated match passed', path)
        finally:
            proc.terminate()
            proc.wait()
            for f, backup in zip(files, backups):
                if backup is None:
                    f.unlink(missing_ok=True)
                else:
                    f.write_bytes(backup)


def launch(args, sticks, emulator, dedicated=False):
    automated = args.action not in ('run', 'dedicated', 'server-lan')
    title = {'probe': 'LINKCHECK', 'crossing-check': 'CROSSING'}.get(args.action, 'HALO')
    processes = []
    sockets = []
    try:
        for role, stick in enumerate(sticks):
            configure(stick, role, online=dedicated)
            if not dedicated:
                set_relay_txt(stick, None)
            pbp = stick / 'PSP/GAME' / title / 'EBOOT.PBP'
            if not pbp.is_file():
                raise SystemExit('Run python3 tools/dev.py pair prepare first.')
            log = stick / 'emulator.log'
            log.write_text('')
            command = [emulator, '--memstick=' + str(stick), '--windowed',
                       '--xres=480', '--yres=272', '--no-recent', '--no-save-config',
                       '--skip-logo', '--pause-menu-exit', '--escape-exit',
                       '--port-offset=' + ('0' if dedicated else '10000'), '--log=' + str(log)]
            if automated:
                command.extend(['--debugger=' + str(19420+role), '--loglevel=4'])
            env = dict(os.environ, XDG_CONFIG_HOME=str(stick / 'config'))
            with (stick / 'console.log').open('w') as out:
                proc = subprocess.Popen(command + [str(pbp)], cwd=stick, env=env,
                                        stdout=out, stderr=subprocess.STDOUT)
            processes.append(proc)
            print('[pair]', stick.name, proc.pid, log, flush=True)
            if automated:
                sockets.append(connect(19420+role, proc))
            else:
                time.sleep(1)
            if proc.poll() is not None:
                raise SystemExit(f'Check {stick / "console.log"}')
        if automated:
            check(args, sticks, sockets, prefix="server_" if dedicated else "")
        else:
            for proc in processes:
                proc.wait()
    finally:
        for ws in sockets:
            ws.close()
        for proc in processes:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(4)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def connect(port, proc):
    import websocket
    deadline = time.monotonic() + 20
    while proc.poll() is None and time.monotonic() < deadline:
        try:
            return websocket.create_connection(f'ws://127.0.0.1:{port}/debugger',
                    subprotocols=['debugger.ppsspp.org'], timeout=8, suppress_origin=True)
        except OSError:
            time.sleep(.2)
    raise RuntimeError(f'PPSSPP debugger unavailable on {port}')


def request(ws, event, **kwargs):
    import json
    ticket = str(time.monotonic_ns())
    ws.send(json.dumps(dict(event=event, ticket=ticket, **kwargs)))
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        reply = json.loads(ws.recv())
        if reply.get('ticket') != ticket:
            continue
        if reply['event'] == 'error':
            raise RuntimeError(reply)
        return reply
    raise TimeoutError(event)


def check(args, sticks, sockets, prefix=''):
    import base64
    def snap(name, *, first_only=False):
        for stick, ws in zip(sticks, sockets):
            if first_only and stick != sticks[0]:
                break
            ws.send('{"event":"cpu.stepping"}')
            try:
                for _ in range(50):
                    if request(ws, 'cpu.status')['stepping']:
                        break
                    time.sleep(.01)
                reply = request(ws, 'gpu.buffer.screenshot')
            finally:
                ws.send('{"event":"cpu.resume"}')
            uri = reply['uri']
            path = stick / (prefix + name + '.png')
            path.write_bytes(base64.b64decode(uri.split(',', 1)[1]))
            if not first_only:
                print('[pair]', path, flush=True)

    def tap(index, *buttons):
        for button in buttons:
            request(sockets[index], 'input.buttons.press', button=button, duration=6)
            time.sleep(.2)

    time.sleep(3)
    snap('boot')
    if args.action == 'armor-check':
        tap(0, 'cross', 'up', 'up', 'cross')
        time.sleep(2)  # Wait for PPSSPP's startup notification to clear.
        snap('options')
        tap(0, 'up', 'cross')
        snap('stock')
        tap(0, 'down', 'left', 'left', 'down', 'down', 'down', 'left')
        snap('shoulder')
        tap(0, 'down', 'right', 'down', 'right', 'right')
        snap('chest')
        tap(0, 'down', 'left', 'down', 'right', 'right')
        snap('armor')
        tap(0, 'down', 'cross', 'up', 'cross')
        snap('stats')
        tap(0, 'circle', 'circle')
        return
    if args.action == 'directory-check':
        game = sticks[0] / 'PSP/GAME/HALO'
        trace = game / 'mp_trace.txt'
        tap(0, 'down', 'down', 'cross', 'up', 'up', 'cross')
        time.sleep(1)
        if args.directory_off:
            tap(0, 'triangle')
            time.sleep(1)
            snap('disabled')
            if trace.exists() and 'browser opened' in trace.read_text():
                raise SystemExit('Discovery unexpectedly started when disabled.')
        else:
            time.sleep(3)
            snap('browser')
            tap(0, 'select')
            time.sleep(.5)
            snap('address')
            tap(0, 'triangle')
            time.sleep(1)
            tap(0, 'rtrigger', 'triangle')
            time.sleep(.5)
            snap('favorites')
            favorites = game / 'favorites.txt'
            if not favorites.exists() or favorites.read_text().strip() != args.first_address:
                raise SystemExit(f'Favorite did not match first listing. See {trace}')
            tap(0, 'triangle', 'triangle')
            snap('region')
            tap(0, 'triangle', 'cross')
            snap('incompatible')
            tap(0, 'triangle', 'square')
            time.sleep(2)
        tap(0, 'cross')
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if trace.exists() and 'inet room list ok' in trace.read_text():
                time.sleep(.5)
                snap('direct' if args.directory_off else 'rooms')
                if not args.directory_off and (game / 'server.txt').read_text().splitlines()[0] != args.first_address:
                    raise SystemExit('Wrong game address selected')
                return
            time.sleep(.15)
        snap('unexpected')
        raise SystemExit(f'No room list received. See {trace}')
    if args.action == 'recovery-check':
        trace = sticks[0] / 'PSP/GAME/HALO/mp_trace.txt'

        def wait_for(marker, count=1, timeout=18):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                if trace.exists() and trace.read_text().count(marker) >= count:
                    time.sleep(.3)
                    return
                time.sleep(.1)
            snap('unexpected')
            raise SystemExit(f'Missing {marker}. See {trace}')

        # The multiplayer beta starts on Multiplayer, then Local Practice.
        tap(0, 'cross', 'down', 'cross')
        time.sleep(1)  # Wait out PPSSPP’s debugger notification.
        snap('endpoint')
        tap(0, 'cross')
        wait_for('inet room list ok')
        snap('initial')
        # Square creates a new scan on the warm link and resets the trace.
        args.pause_list.set()
        tap(0, 'square')
        wait_for('warm reuse')
        snap('searching')
        wait_for('recovery_profile')
        wait_for('switch_connect')
        wait_for('inet connect rc=0x00000000', count=2)
        snap('retry')
        args.pause_list.clear()
        wait_for('inet room list ok')
        snap('recovered')
        # A server that disappears after discovery cannot stay selectable.
        args.pause_list.set()
        wait_for('inet room list expired')
        snap('expired')
        log = trace.read_text()
        if log.count('inet retry stale Wi-Fi') != 1 or log.count('inet room list ok') != 1:
            raise SystemExit(f'Expected one reconnect and one recovered room list. See {trace}')
        print('[pair] Recovered once, then expired the unresponsive room list.')
        return
    if args.action == 'keyboard-check':
        def edit(name, *keys):
            tap(0, 'cross')
            time.sleep(.8)
            snap(name)
            tap(0, *keys, 'start', 'start')
            time.sleep(.9)
            snap(name + '_edited')

        tap(0, 'down', 'down', 'cross', 'down', 'down', 'down', 'cross')
        snap('profile')
        edit('name', 'cross')  # append 1 to HOST
        tap(0, 'circle', 'down', 'cross')
        snap('address')
        for field in ('ip', 'port'):
            tap(0, 'down')
            edit(field, 'circle', 'cross')  # replace the last digit with 1
        tap(0, 'start')
        time.sleep(1)
        return
    if args.action == 'probe':
        tap(0, 'cross')
        tap(1, 'cross')
        time.sleep(6)
        snap('probe')
        return
    if args.action in ('server-check', 'finish-check', 'crossing-check'):
        for i in (0, 1):
            tap(i, 'cross')
        snap('menu')
        for i in (0, 1):
            tap(i, 'down', 'cross')
        snap('address')
        for i in (0, 1):
            tap(i, 'cross')
        time.sleep(4)
        snap('discovery')  # A single room joins automatically.
        time.sleep(2.5)
        snap('room')
        tap(0, 'cross')
        time.sleep(.8)
        snap('ready')
        tap(1, 'cross')
    else:
        tap(0, 'down', 'down', 'cross', 'down', 'cross')
        time.sleep(3)
        tap(1, 'down', 'down', 'cross', 'down', 'down', 'cross')
        time.sleep(4)
        snap('discovery')
        # One-click Join: pressing Cross on the room skips peer selection & offer screens and lands straight in lobby!
        tap(1, 'cross')
        time.sleep(2.2)
        snap('room')
        tap(0, 'cross')
        tap(1, 'cross')
        time.sleep(1)
        snap('ready')
        # Host starts the 1v1 Battle Creek match!
        tap(0, 'start')
    time.sleep(0.35)
    snap('loading')
    time.sleep(2.2)
    snap('countdown')
    time.sleep(3.6)
    if args.action == 'crossing-check':
        from pair_crossing import run
        run(sticks, sockets, request, snap, args.runner_burst)
        return
    if args.action == 'server-check':
        server_log = sticks[0].parent / 'server.log'
        deadline = time.monotonic() + 22
        while 'Playing tick=240 ' not in server_log.read_text():
            if time.monotonic() >= deadline:
                raise SystemExit(f'First match did not reach tick 240. See {server_log}')
            time.sleep(.2)
    snap('playing')
    if args.action == 'finish-check':
        finish_check(sticks, sockets, tap, snap)
        return
    # Exercise live networked movement, weapon swap, firing, and Ad Hoc scoreboard on both peers
    request(sockets[0], 'input.buttons.press', button='triangle', duration=28)
    request(sockets[1], 'input.buttons.press', button='triangle', duration=18)
    time.sleep(0.9)
    request(sockets[0], 'input.buttons.press', button='rtrigger', duration=14)
    request(sockets[1], 'input.buttons.press', button='rtrigger', duration=14)
    time.sleep(0.7)
    snap('combat')
    # Open Scoreboard on Host via Pause -> Scoreboard, then return cleanly to Pause -> Quit
    tap(0, 'start', 'down', 'cross')
    time.sleep(0.4)
    snap('scoreboard')
    # Scoreboard returns to Resume. Quit is below the debug overlay.
    tap(0, 'circle', 'down', 'down', 'down', 'down', 'down', 'cross')
    time.sleep(1.5)
    snap('after_leave')
    if args.action == 'server-check':
        # The first player reconnects to the surviving player's open slot.
        tap(0, 'cross')
        time.sleep(5)
        snap('rejoined')
        tap(0, 'cross')
        tap(1, 'cross')
        server_log = sticks[0].parent / 'server.log'
        deadline = time.monotonic() + 24
        while server_log.read_text().count('Playing tick=120 ') < 2 and time.monotonic() < deadline:
            time.sleep(.2)
        snap('rematch')


def finish_check(sticks, sockets, tap, snap):
    root = sticks[0].parent
    path = root / 'server.log'

    def log():
        data = path.read_text()
        if any(msg in data for msg in ('Round cancelled', 'panicked', 'Match stopped')):
            raise SystemExit('Interrupted match. See ' + str(path))
        return data

    def wait_for(marker, timeout):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if marker in log():
                return
            time.sleep(.1)
        raise SystemExit(f'Missing {marker}. See {path}')

    wait_for('Playing tick=0', 12)
    (root / 'finish-frame-count.txt').unlink(missing_ok=True)
    frames = sticks[0] / 'server_frames'
    frames.mkdir(exist_ok=True)
    start = time.monotonic()
    n = 0
    score = 0
    while 'Score [15, 1]' not in (data := log()):
        now = time.monotonic()
        if now - start > 190:
            raise SystemExit('No winning kill within 190s. See ' + str(path))
        if data.count('Score ') > score:
            score = data.count('Score ')
            print('[pair]', data.split('Score ')[-1].splitlines()[0], flush=True)
        # Keep debugger stalls off most of the round. Record short excerpts
        # during the opening duel and the last two lives.
        if now - start < 12 or score >= 14:
            snap(f'frames/{n:04}', first_only=True)
            n += 1
        time.sleep(max(.02, .15 - (time.monotonic() - now)))
    time.sleep(.4)
    snap('results')
    wait_for('Final score [15, 1] deaths=[1, 15]', 8)
    data = log()
    if data.count('Score ') != 16 or 'respawns=[1, 14]' not in data:
        raise SystemExit('Wrong score or respawn count. See ' + str(path))
    tick = re.search(r'Final score .* tick=(\d+)', data)[1]
    # Both clients acknowledge the same server seat order.
    for seat in (1, 2):
        wait_for(f'Result ack seat={seat} tick={tick} kills=[15, 1] deaths=[1, 15]', 1)
    time.sleep(1.6)
    snap('postgame')
    for i in (0, 1):
        tap(i, 'cross', 'cross')  # Dismiss the carnage report, then ready up.
    deadline = time.monotonic() + 35
    while 'Playing tick=120 ' not in log().split('Final score')[-1]:
        if time.monotonic() > deadline:
            raise SystemExit('Rematch did not start. See ' + str(path))
        time.sleep(.2)
    snap('rematch')
    for ws in sockets:
        request(ws, 'input.buttons.press', button='rtrigger', duration=20)
    deadline = time.monotonic() + 5
    while True:
        data = log()
        rematch = data.split('Final score')[-1]
        if re.search(r'fired=[1-9]\d*,[1-9]\d*', rematch) or time.monotonic() >= deadline:
            break
        time.sleep(.2)
    if (not re.search(r'Playing tick=0 (?:pings=\[[^\n]*?\] )?fired=0,0 ', rematch) or
            not re.search(r'fired=[1-9]\d*,[1-9]\d*', rematch) or 'Left seat' in data):
        raise SystemExit('Rematch weapon check failed. See ' + str(path))
    snap('rematch_fire')
    (root / 'finish-frame-count.txt').write_text(str(n))
    print('[pair] First to 15, both result acknowledgments and live rematch passed', path)


def finish_clip(root):
    """Encode only the excerpts and result screens from a successful run."""
    count = root / 'finish-frame-count.txt'
    if not count.is_file():
        raise SystemExit('Run pair finish-check first.')
    if not shutil.which('ffmpeg'):
        raise SystemExit('finish-clip requires ffmpeg on PATH.')
    host = root / 'host'
    output = root / 'finish.mp4'
    frames = [(host / 'server_frames' / f'{i:04}.png', 1) for i in range(int(count.read_text()))]
    frames.extend((host / f'server_{name}.png', hold) for name, hold in
                  [('results', 24), ('postgame', 16), ('rematch', 8), ('rematch_fire', 8)])
    with subprocess.Popen(['ffmpeg', '-v', 'error', '-y', '-f', 'image2pipe', '-framerate', '8',
                           '-vcodec', 'png', '-i', '-', '-an', '-vf', 'scale=480:272:flags=area',
                           '-c:v', 'libx264', '-threads', '1', '-crf', '17', '-pix_fmt', 'yuv420p',
                           '-movflags', '+faststart', str(output)], stdin=subprocess.PIPE) as encoder:
        for path, repeats in frames:
            image = path.read_bytes()
            for _ in range(repeats):
                encoder.stdin.write(image)
        encoder.stdin.close()
        if encoder.wait() != 0:
            raise SystemExit('ffmpeg failed to encode the match.')
    print('[pair] Silent accelerated excerpts', output)
