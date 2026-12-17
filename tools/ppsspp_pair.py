"""Private, reproducible PPSSPP memory sticks. Invoked by tools/dev.py pair."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import time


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
    check_temp()
    launch(args, sticks, emulator)


def configure(stick, role):
    # Create only files in the pair's private memory sticks. Never reuse
    # installed saves, plugins, debugger settings or an external server.
    system = stick / 'PSP/SYSTEM'
    system.mkdir(parents=True, exist_ok=True)
    (system / 'ppsspp.ini').write_text(f"""[General]
FirstRun = False
CheckForNewVersion = False
EnablePlugins = False
Enable Logging = True
RemoteDebuggerLocal = True
PauseOnLostFocus = False
PauseWhenMinimized = False
WindowX = {50 + role * 500}
WindowY = 110
WindowWidth = 480
WindowHeight = 272
[Sound]
MuteOnLostFocus = True
[Control]
ShowTouchControls = False
[SystemParam]
PSPModel = 1
NickName = {'Host' if role == 0 else 'Guest'}
MacAddress = 02:48:41:4c:4f:0{role + 1}
WlanAdhocChannel = 0
[Network]
EnableWlan = True
EnableAdhocServer = {role == 0}
proAdhocServer = localhost
PortOffset = 10000
AdhocServerRelayMode = 1
AdhocUseUdp = False
EnableUPnP = False
""", encoding='utf-8-sig')
    controls = system / 'controls.ini'
    if not controls.exists():
        shutil.copy2(Path(__file__).with_name('ppsspp_pc_controls.ini'), controls)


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
