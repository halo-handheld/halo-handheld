"""Private, reproducible PPSSPP memory sticks. Invoked by tools/dev.py pair."""
import argparse
import hashlib
import os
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
    games = [stick / 'PSP/GAME/HALO' for stick in sticks]
    if args.action in ('prepare', 'build'):
        build(args, games[0])
        games[1].mkdir(parents=True, exist_ok=True)
        shutil.copy2(games[0] / 'EBOOT.PBP', games[1])
        if args.action == 'build':
            return
        source = Path(installed) / 'packs'
        packs = games[0] / 'packs'
        shutil.copytree(source / 'ui', packs / 'ui', dirs_exist_ok=True)
        for code in ('beavercreek', 'bloodgulch'):
            shutil.copytree(source / code, packs / code, dirs_exist_ok=True)
            cook(argparse.Namespace(map=code, bsp=0, props=False, shared=False,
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
    if args.action == 'lan':
        check_temp()
        launch_lan(args, sticks[0], emulator)
        return
    check_temp()
    launch(args, sticks, emulator)


def configure(stick, role, lan_ip=None):
    # Create only files in the pair's private memory sticks. Never reuse
    # installed saves, plugins, debugger settings or an external server.
    system = stick / 'PSP/SYSTEM'
    system.mkdir(parents=True, exist_ok=True)
    if lan_ip:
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
MuteOnLostFocus = {not bool(lan_ip)}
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


def launch_lan(args, stick, emulator):
    lan_ip = getattr(args, 'ip', None) or detect_lan_ip()
    configure(stick, 0, lan_ip=lan_ip)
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


def launch(args, sticks, emulator):
    automated = args.action != 'run'
    title = 'LINKCHECK' if args.action == 'probe' else 'HALO'
    processes = []
    sockets = []
    try:
        for role, stick in enumerate(sticks):
            configure(stick, role)
            pbp = stick / 'PSP/GAME' / title / 'EBOOT.PBP'
            if not pbp.is_file():
                raise SystemExit('Run python3 tools/dev.py pair prepare first.')
            log = stick / 'emulator.log'
            log.write_text('')
            command = [emulator, '--memstick=' + str(stick), '--windowed',
                       '--xres=480', '--yres=272', '--no-recent', '--no-save-config',
                       '--skip-logo', '--pause-menu-exit', '--escape-exit',
                       '--port-offset=10000', '--log=' + str(log)]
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
            check(args, sticks, sockets)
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


def check(args, sticks, sockets):
    import base64
    def snap(name):
        for stick, ws in zip(sticks, sockets):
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
            path = stick / (name + '.png')
            path.write_bytes(base64.b64decode(uri.split(',', 1)[1]))
            print('[pair]', path, flush=True)

    def tap(index, *buttons):
        for button in buttons:
            request(sockets[index], 'input.buttons.press', button=button, duration=6)
            time.sleep(.2)

    time.sleep(3)
    snap('boot')
    if args.action == 'probe':
        tap(0, 'cross')
        tap(1, 'cross')
        time.sleep(6)
        snap('probe')
        return
    tap(0, 'down', 'down', 'cross', 'down', 'cross')
    time.sleep(3)
    tap(1, 'down', 'down', 'cross', 'down', 'down', 'cross')
    time.sleep(4)
    snap('discovery')
    tap(1, 'cross')
    time.sleep(2)
    snap('peer')
    tap(1, 'down', 'cross')
    time.sleep(1.2)
    snap('offer')
    tap(1, 'cross')
    time.sleep(1)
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
    snap('playing')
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
    # Circle exits Scoreboard -> PauseMenu (cursor=0), then 4x Down -> Quit to Main Menu -> Cross
    tap(0, 'circle', 'down', 'down', 'down', 'down', 'cross')
    time.sleep(1.5)
    snap('after_leave')
