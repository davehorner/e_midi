// Lightweight e_midi Web Audio backend: bounded voices, short lookahead, no samples.
const MAX_VOICES = 32;
let context, master, compressor, timer, groupMix, pauseTimer;
let notes = new Float32Array(), duration = 0, cursor = 0, offset = 0, started = 0;
let playing = false, requested = false, muted = false, volume = 0.4, message = '';
let generation = 0;
let transpose = 0;
export function setTranspose(value) {
    transpose = Math.max(-12, Math.min(12, value));
    for (const voice of voices) voice.osc.frequency.setTargetAtTime(440 * 2 ** ((voice.key + transpose - 69) / 12), context.currentTime, 0.01);
}
let stride = 6, allowedParts = null, networkMode = false;
const epoch = Date.now(), monotonicStart = globalThis.performance?.now() ?? 0;
export function networkNow() { return epoch + (globalThis.performance?.now() ?? monotonicStart) - monotonicStart; }
export function networkStartPending() {return !!(playing && context && context.currentTime < started);}
const voices = new Set();
function position() { return Math.max(0, Math.min(duration, offset + (playing ? context.currentTime - started : 0))); }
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
    clearTimeout(pauseTimer); pauseTimer = undefined;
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
    groupMix = context.createGain(); groupMix.connect(master);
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
    osc.frequency.value = 440 * 2 ** ((key + transpose - 69) / 12);
    length = Math.max(0.015, Math.min(channel === 9 ? 0.09 : 12, length));
    const amplitude = (channel === 9 ? 0.035 : 0.07) * (velocity / 127) ** 1.5;
    envelope.gain.setValueAtTime(0.0001, at);
    envelope.gain.linearRampToValueAtTime(amplitude, at + 0.006);
    envelope.gain.exponentialRampToValueAtTime(Math.max(0.0001, amplitude * 0.45), at + Math.min(0.12, length * 0.5));
    envelope.gain.setTargetAtTime(0.0001, at + length, 0.055);
    osc.connect(envelope); envelope.connect(groupMix);
    const voice = {osc, key, gain: envelope}; voices.add(voice);
    osc.onended = () => { voices.delete(voice); osc.disconnect(); envelope.disconnect(); };
    osc.start(at); osc.stop(at + length + 0.3);
}
function schedule() {
    if (!playing) return;
    if (context.currentTime + 0.12 < started) return;
    const now = Math.max(offset, offset + context.currentTime - started);
    if (now >= duration) { stop(!networkMode); offset = duration; message = 'Finished'; return; }
    while (cursor < notes.length && notes[cursor] <= now + 0.12) {
        const start = notes[cursor], end = start + notes[cursor + 1];
        if (end > now && (!allowedParts || allowedParts.has(notes[cursor + 6]))) {
            const at = Math.max(context.currentTime, started + Math.max(start,offset) - offset);
            note(at, end - Math.max(start, now), ...notes.subarray(cursor + 2, cursor + 6));
        }
        cursor += stride;
    }
}
export function loadSong(data, seconds) {
    stop(); notes = data; duration = seconds; offset = cursor = 0; message = 'Ready'; stride = 6; allowedParts = null; networkMode = false;
    if (groupMix) {groupMix.gain.cancelScheduledValues?.(0); groupMix.gain.setValueAtTime(1, context.currentTime);}
}
// These hooks are called by the Rust e_midi browser session, not the viewer.
export function enableNetworkAudio() {
    try { init(); context.resume().catch(e => {message='Audio: '+e.message;}); return ''; }
    catch (e) { return e.message; }
}
export function networkAudioReady() { return context?.state === 'running' && (typeof document === 'undefined' || !document.hidden); }
function outputTime(atMs) {
    const ts=context.getOutputTimestamp?.();
    if (ts?.contextTime > 0 && ts.performanceTime > 0) {
        return ts.contextTime + ((globalThis.performance.now() + atMs - networkNow()) - ts.performanceTime)/1000;
    }
    return context.currentTime + (atMs-networkNow())/1000 - (context.outputLatency ?? context.baseLatency ?? 0);
}
export function scheduleNetworkSong(data, seconds, atMs, parts, intervals, positionSeconds=0, running=true) {
    if (!networkAudioReady()) {message='Tap Join groups to enable audio';return NaN;}
    stop(false); notes=data; duration=seconds; stride=7; allowedParts=new Set(parts); networkMode=true;
    offset=Math.max(0,Math.min(seconds,positionSeconds));cursor=0;started=outputTime(atMs);
    const late=Math.max(0,context.currentTime-started);
    groupMix.gain.cancelScheduledValues(0);groupMix.gain.setValueAtTime(0,context.currentTime);
    if (!running) {playing=false;requested=false;message='Joined paused host';return 0;}
    for (let i=0;i<intervals.length;i+=2) {
        const begin=started+intervals[i]-offset,end=started+intervals[i+1]-offset;
        if (end<=context.currentTime) continue;
        const a=Math.max(context.currentTime,started,begin),b=Math.max(a,end);
        if (end<=a) continue;
        const ramp=Math.min(0.003,(b-a)/2);
        groupMix.gain.setValueAtTime(0,a);
        groupMix.gain.linearRampToValueAtTime(1,a+ramp);
        groupMix.gain.setValueAtTime(1,b-ramp);
        groupMix.gain.linearRampToValueAtTime(0,b);
    }
    playing=true;requested=false;message='Group playback';
    schedule();timer=setInterval(schedule,25);
    return late*1000;
}
export function pauseNetworkAt(atMs) {
    if (!playing) return 0;
    const at=outputTime(atMs),atPosition=Math.max(0,offset+at-started);
    groupMix.gain.cancelScheduledValues(Math.max(context.currentTime,at));
    groupMix.gain.setValueAtTime(0,Math.max(context.currentTime,at));
    clearTimeout(pauseTimer);
    pauseTimer=setTimeout(()=>{stop(false);offset=atPosition;message='Paused by host';},Math.max(0,(at-context.currentTime)*1000));
    return Math.max(0,context.currentTime-at)*1000;
}
export function heardPosition() {return playing ? Math.max(offset,Math.min(duration,offset+outputTime(networkNow())-started)) : offset;}
export function stopNetworkAudio() {stop(false);allowedParts=null;networkMode=false;if(groupMix){groupMix.gain.cancelScheduledValues(0);groupMix.gain.setValueAtTime(1,context.currentTime);}}
export function chooseNetworkEndpoint(edit=false) {
    let previous='';try {previous=localStorage.getItem('emidi-browser-endpoint')||'';}catch(_){}
    const supplied=typeof location!=='undefined' ? (new URLSearchParams(location.hash.slice(1)).get('music') || new URLSearchParams(location.search).get('music')) : null;
    const endpoint=(!edit && supplied) || globalThis.prompt?.('Paste the browser join URL copied from a native viewer',previous||supplied||'');
    if (!endpoint) return '';
    let value=endpoint.trim();
    try {const parsed=new URL(value);const supplied=new URLSearchParams(parsed.hash.slice(1)).get('music') || parsed.searchParams.get('music');if(supplied)value=supplied;}catch(_){}
    if (!/^wss?:\/\//.test(value)) {message='Join URL must start with ws:// or wss://';return '';}
    try {localStorage.setItem('emidi-browser-endpoint',value);}catch(_){}
    // Replace a stale fragment after Connection… so later Join clicks use the repair.
    if (typeof location !== 'undefined' && globalThis.history?.replaceState) {
        const page=new URL(location.href);
        page.searchParams.delete('music');
        const fragment=new URLSearchParams(page.hash.slice(1));
        fragment.set('music',value);page.hash=fragment.toString();
        history.replaceState(null,'',page.href);
    }
    return value;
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
