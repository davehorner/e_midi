"""Exercise the actual native e_midi executable and its audio output meters."""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
PACKAGE = ROOT / 'e_midi'
EXE = PACKAGE.parent / 'target/debug/e_midi.exe'
if len(sys.argv) > 1:
    EXE = pathlib.Path(sys.argv[1]).resolve()
results = []

def run(name, args, silent=False):
    result = subprocess.run([str(EXE), *args, '--duration', '3', '--meters'],
                            capture_output=True, text=True, timeout=25)
    assert result.returncode == 0, result.stdout + result.stderr
    frames = [json.loads(line.removeprefix('EMIDI_AUDIO '))
              for line in result.stdout.splitlines() if line.startswith('EMIDI_AUDIO ')]
    assert frames and max(f['position'] for f in frames) > 1, result.stdout
    rms = [max(f['rms'][ch] for f in frames) for ch in range(2)]
    peak = [max(f['peak'][ch] for f in frames) for ch in range(2)]
    # Peak hold captures short gated tones between the CLI's meter reports.
    assert all(v <= -99 for v in peak) if silent else all(v > -65 for v in peak), result.stdout
    results.append(dict(test=name, rms=rms, peak=peak, position=frames[-1]['position'], passed=True))
    print(name, 'PASS', rms, flush=True)

catalog = subprocess.run([str(EXE), 'list'], capture_output=True, text=True, check=True).stdout
assert catalog.count('[Pd]') == 5, catalog
for index in range(15, 20):
    run(f'embedded-{index}', ['play', str(index)])
run('external-song', ['play-file', str(PACKAGE / 'puredata/fuego-salsa.pd')])
run('external-companions', ['play-file', str(PACKAGE / 'puredata/sync-test/clocked-tone.pd')])
run('muted', ['play', '15', '--muted'], silent=True)
run('zero-volume', ['play', '15', '--volume', '0'], silent=True)
for args in [['play', '15', '--duration', '0'], ['play', '15', '--duration', 'NaN'],
             ['play-file', 'missing.pd']]:
    result = subprocess.run([str(EXE), *args], capture_output=True, text=True, timeout=15)
    assert result.returncode != 0, args
output = ROOT / 'target/emidi-cli-pd-results.json'
output.parent.mkdir(exist_ok=True)
output.write_text(json.dumps(results, indent=2) + '\n')
print('All CLI Pd checks passed:', output)
