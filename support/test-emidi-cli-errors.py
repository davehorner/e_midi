"""CLI argument, invalid source, looping and console interruption checks."""
import pathlib
import signal
import subprocess
import time

root = pathlib.Path(__file__).resolve().parents[1]
exe = root / 'target/debug/e_midi.exe'
bad = root / 'target/invalid-midi.mid'
bad.write_bytes(b'not a MIDI file')
bad_pd = root / 'target/invalid-patch.pd'
bad_pd.write_bytes(b'not a Pd patch')
for args in [['play-file', str(bad)], ['play', '99999'],
             ['play-file', str(bad_pd)],
             ['play', '15', '--tempo', '120'], ['play', '15', '--volume', '101']]:
    p = subprocess.run([str(exe), *args], capture_output=True, text=True, timeout=10)
    assert p.returncode != 0, (args, p.stdout, p.stderr)
    print('PASS rejection', args, flush=True)
for flag in ['--loop-playlist', '--loop-individual-songs']:
    p = subprocess.run([str(exe), flag, 'play', '4', '--duration', '3', '--muted'],
                       capture_output=True, text=True, timeout=15)
    assert p.returncode == 0 and p.stdout.count('Playing coin.mid') >= 2, p.stdout+p.stderr
    print('PASS', flag, flush=True)
p = subprocess.Popen([str(exe), 'play', '15', '--muted'],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                     creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
try:
    time.sleep(2)
    p.send_signal(signal.CTRL_BREAK_EVENT)
    stdout, stderr = p.communicate(timeout=10)
    assert p.returncode == 0, (p.returncode, stdout, stderr)
    print('PASS console interruption', flush=True)
finally:
    if p.poll() is None:
        p.kill()
        p.wait()
