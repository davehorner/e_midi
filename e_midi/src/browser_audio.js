// Lightweight e_midi Web Audio backend: bounded voices, short lookahead, no samples.
const MAX_VOICES = 32;
let context, master, compressor, timer;
let notes = new Float32Array(), duration = 0, cursor = 0, offset = 0, started = 0;
let playing = false, requested = false, muted = false, volume = 0.4, message = '';
let generation = 0;
const voices = new Set();
function position() { return Math.min(duration, offset + (playing ? context.currentTime - started : 0)); }
function silence() {
    for (const voice of voices) {
        try { voice.osc.stop(); } catch (_) {}
        voice.osc.disconnect(); voice.gain.disconnect();
    }
    voices.clear();
}
function stop(suspend = true) {
    generation++;
    if (playing) offset = position();
    playing = requested = false;
    clearInterval(timer); timer = undefined; silence();
    if (suspend && context?.state === 'running') context.suspend().catch(() => {});
}
function gain() {
    if (master) master.gain.setTargetAtTime(muted ? 0 : volume, context.currentTime, 0.01);
}
function init() {
    if (context && context.state !== 'closed') return;
    const Audio = globalThis.AudioContext || globalThis.webkitAudioContext;
    if (!Audio) throw new Error('Web Audio is unavailable in this browser');
    context = new Audio({latencyHint: 'playback'});
    master = context.createGain();
    compressor = context.createDynamicsCompressor();
    master.connect(compressor); compressor.connect(context.destination); gain();
    context.onstatechange = () => {
        if (playing && context.state !== 'running') {
            stop(false); message = 'Audio interrupted; tap Play to resume';
        }
    };
}
function note(at, length, channel, key, velocity, program) {
    if (voices.size >= MAX_VOICES) {
        const oldest = voices.values().next().value;
        try { oldest.osc.stop(); } catch (_) {}
        oldest.osc.disconnect(); oldest.gain.disconnect(); voices.delete(oldest);
    }
    const osc = context.createOscillator(), envelope = context.createGain();
    const family = Math.floor(program / 8);
    osc.type = channel === 9 ? 'square' : family === 4 ? 'sine' : family === 7 ? 'sawtooth' : 'triangle';
    osc.frequency.value = 440 * 2 ** ((key - 69) / 12);
    length = Math.max(0.015, Math.min(channel === 9 ? 0.09 : 12, length));
    const amplitude = (channel === 9 ? 0.035 : 0.07) * (velocity / 127) ** 1.5;
    envelope.gain.setValueAtTime(0.0001, at);
    envelope.gain.linearRampToValueAtTime(amplitude, at + 0.006);
    envelope.gain.exponentialRampToValueAtTime(Math.max(0.0001, amplitude * 0.45), at + Math.min(0.12, length * 0.5));
    envelope.gain.setTargetAtTime(0.0001, at + length, 0.055);
    osc.connect(envelope); envelope.connect(master);
    const voice = {osc, gain: envelope}; voices.add(voice);
    osc.onended = () => { voices.delete(voice); osc.disconnect(); envelope.disconnect(); };
    osc.start(at); osc.stop(at + length + 0.3);
}
function schedule() {
    if (!playing) return;
    const now = position();
    if (now >= duration) { stop(); offset = duration; message = 'Finished'; return; }
    while (cursor < notes.length && notes[cursor] <= now + 0.12) {
        const start = notes[cursor], end = start + notes[cursor + 1];
        if (end > now) {
            const delay = Math.max(0, start - now);
            note(context.currentTime + delay, end - Math.max(start, now), ...notes.subarray(cursor + 2, cursor + 6));
        }
        cursor += 6;
    }
}
export function loadSong(data, seconds) {
    stop(); notes = data; duration = seconds; offset = cursor = 0; message = 'Ready';
}
export function togglePlayback() {
    if (playing || requested) { stop(); message = 'Paused'; return; }
    try {
        init(); requested = true; message = 'Starting';
        const attempt = ++generation;
        // Call resume in the UI gesture, not in a later timer callback.
        context.resume().then(() => {
            if (!requested || attempt !== generation) return;
            if (context.state !== 'running') { requested = false; message = 'Tap Play to enable audio'; return; }
            if (offset >= duration) offset = 0;
            started = context.currentTime; cursor = 0; playing = true; requested = false; message = 'Playing';
            schedule(); timer = setInterval(schedule, 25);
        }).catch(error => {
            if (attempt === generation) { requested = false; message = 'Audio: ' + error.message; }
        });
    } catch (error) { requested = false; message = 'Audio: ' + error.message; }
}
export function setMuted(value) { muted = value; gain(); }
export function setVolume(value) { volume = Math.max(0, Math.min(1, value)); gain(); }
function clock(seconds) { return Math.floor(seconds / 60) + ':' + String(Math.floor(seconds % 60)).padStart(2, '0'); }
export function readState() {
    return [playing || requested, message + (duration ? ' ' + clock(position()) + ' / ' + clock(duration) : ''), voices.size];
}
if (typeof document !== 'undefined') document.addEventListener('visibilitychange', () => {
    if (document.hidden && (playing || requested)) { stop(); message = 'Paused'; }
});
if (typeof addEventListener !== 'undefined') addEventListener('pagehide', () => {
    stop(false); context?.close().catch(() => {});
});
