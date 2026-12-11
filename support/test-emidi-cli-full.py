"""Play every embedded Pd arrangement to its natural end through the CLI."""
import json
import pathlib
import subprocess
import time

root = pathlib.Path(__file__).resolve().parents[1]
exe = root / 'target/debug/e_midi.exe'
results = []
for index in range(15, 20):
    start = time.monotonic()
    result = subprocess.run([str(exe), 'play', str(index), '--meters'],
                            capture_output=True, text=True, timeout=420)
    frames = [json.loads(line[len('EMIDI_AUDIO '):]) for line in result.stdout.splitlines()
              if line.startswith('EMIDI_AUDIO ')]
    (root / f'target/emidi-full-{index}.log').write_text(result.stdout + result.stderr)
    assert result.returncode == 0 and frames, result.stdout + result.stderr
    assert max(f['position'] for f in frames) > 50, frames[-1]
    assert all(max(f['peak'][c] for f in frames) > -65 for c in range(2))
    # Meter reports are periodic; process success without --duration proves
    # the natural end. The last report must also reach the displayed duration.
    duration = frames[-1]['status'].split(' / ')[1].split(' ')[0]
    minutes, seconds = map(int, duration.split(':'))
    assert abs(frames[-1]['position'] - (60*minutes+seconds)) < 1, frames[-1]
    results.append(dict(index=index, filename=frames[-1]['filename'],
                        elapsed=time.monotonic()-start, final=frames[-1], passed=True))
    (root / 'target/emidi-cli-full-results.json').write_text(json.dumps(results, indent=2))
    print('PASS', results[-1]['filename'], round(results[-1]['elapsed'], 1), flush=True)
