"""walltrial.py ROUNDS BINARY CASE...: the Wall's first picture on the display, cases in turn.
A CASE is NAME or NAME:VAR=VALUE,VAR=VALUE. Prints for each start the time to the first
picture as presentwatch reads it, and the user cycles and instructions of the process."""
import os, pathlib, subprocess, sys, time, tempfile, re, statistics
TREE = pathlib.Path(os.environ.get('TRIAL_TREE', '/media/data/claude-stick/desk')) / 'benchmarks/compose-vs-cranpose'
sys.path.insert(0, str(TREE))
import linux
ROOT = pathlib.Path(os.environ.get('TRIAL_ROOT', '/media/data/claude-stick/walltrial')); ROOT.mkdir(exist_ok=True)
program = ROOT / 'presentwatch'
if not program.exists(): linux.build_presentwatch(ROOT)
display = os.environ['DISPLAY']; xauth = os.environ.get('XAUTHORITY') or sys.exit('XAUTHORITY')
PERF = ['perf', 'stat', '-x,', '-o', str(ROOT / 'stat.txt'), '-e', 'instructions:u,cycles:u,page-faults,task-clock'] if os.environ.get('TRIAL_PERF', '1') == '1' else []
STAY = float(os.environ.get('TRIAL_STAY', '1.8'))
rounds, binary, cases = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
got = {}
for r in range(rounds):
    for case in (cases if r % 2 == 0 else cases[::-1]):
        name, _, sets = case.partition(':')
        extra = dict(s.split('=', 1) for s in sets.split(',') if s)
        path = extra.pop('BIN', binary)
        home = ROOT / ('home-' + pathlib.Path(path).name + '-' + name); home.mkdir(exist_ok=True)
        env = {**os.environ, 'DISPLAY': display, 'XAUTHORITY': xauth, 'HOME': str(home), 'XDG_CACHE_HOME': str(home / 'cache'),
               'MESA_SHADER_CACHE_DIR': str(home / 'mesa'), 'PERF_FONTS': str(TREE / 'fonts'), 'PERF_CHAT': str(TREE / 'chat-assets'), 'PERF_UPDATES': '1', 'WINIT_X11_SCALE_FACTOR': '1',
               'CRANPOSE_FRAME_STAGE_TELEMETRY_MS': '20', 'CRANPOSE_DESKTOP_FRAME_TELEMETRY_MS': '20', 'CRANPOSE_WGPU_RENDER_STAGE_TELEMETRY_MS': '5', **extra}
        load = os.getloadavg()[0]
        watch = linux.PresentWatch(program, display, xauth)
        log = open(ROOT / 'app.log', 'w'); stat = ROOT / 'stat.txt'
        launched = time.monotonic()
        app = subprocess.Popen([*PERF, path, '--scenario=wall', '--tier=20', '--freeze=2'], stdout=log, stderr=subprocess.STDOUT, env=env, cwd=home, start_new_session=True)
        time.sleep(STAY)
        pids = linux.tree(app.pid)
        first = watch.first_frame(set(pids), launched)
        for pid in pids:
            if pid != app.pid or not PERF:
                try: os.kill(pid, 15)
                except OSError: pass
        try: app.wait(5)
        except subprocess.TimeoutExpired: app.kill()
        watch.stop(); log.close()
        counts = [l.split(',')[0] for l in stat.read_text().splitlines() if l and not l.startswith('#')] if PERF else []
        text = (ROOT / 'app.log').read_text(errors='replace')
        ms = None if first is None else (first - launched) * 1e3
        got.setdefault(name, []).append(ms)
        if r == rounds - 1: print('\n'.join('    ' + l for l in text.splitlines() if 'telemetry' in l or '-stage' in l)[:6000])
        stage = ' '.join(re.findall(r'(?:layout|scene|total|update|render|collect|dispatch|post_layout|prepare|encode|submit|present)[a-z_]*_ms=[\d.]+', '\n'.join([l for l in text.splitlines() if 'telemetry' in l or 'stage' in l][:6])))
        print(f'{name:10} {"none" if ms is None else round(ms)} ms load {load:.0f} counts {counts} {stage}', flush=True)
for name, values in got.items():
    known = sorted(v for v in values if v)
    if known: print(f'{name:10} least {known[0]:.0f} median {statistics.median(known):.0f} of {len(known)}')
