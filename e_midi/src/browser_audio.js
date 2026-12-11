// Lightweight e_midi Web Audio backend: bounded voices, short lookahead, no samples.
const MAX_VOICES = 32;
let playbackBackend='synth',pdPlayer,pdStarting,pdSong='',pdAssetHash='',pdCatalog;
async function preparePd() {
    if(!pdStarting)pdStarting=(async()=>{
        const base=new URL('pd-runtime/',globalThis.document?.baseURI??import.meta.url);
        const {createPdPlayer}=await import(new URL('player.js',base));
        pdPlayer=await createPdPlayer(context,groupMix,base,{patch:pdCatalog?.midiPatch,voice:pdCatalog?.voicePatch});return pdPlayer;
    })().catch(error=>{pdStarting=null;throw error;});
    const player=await pdStarting;
    // Selection may change while WASM or song assets are loading. Only expose
    // the patch that belongs to the current e_midi catalog entry.
    while(playbackBackend==='pd'){
        const id=pdSong,hash=pdAssetHash,catalog=pdCatalog;
        await player.loadSong(id,hash,catalog);
        if(id===pdSong&&hash===pdAssetHash)break;
    }
    player.setActive(playbackBackend==='pd'&&(playing||requested));player.transpose(transpose);return player;
}
// The selected catalog entry chooses its renderer. There is no backend selector.
export function configurePdSong(id,assetHash='',catalog) {
    if(catalog)pdCatalog=catalog;
    if(pdSong===id&&pdAssetHash===assetHash)return;
    pdSong=id;pdAssetHash=assetHash;playbackBackend=id?'pd':'synth';pdPlayer?.clear();pdPlayer?.setActive(false);
    if(id&&context)void preparePd().catch(error=>{message='Pd: '+error.message;});
}
export function pdStatus(){return {backend:playbackBackend,songId:pdPlayer?.songId,ready:pdReady(),error:pdPlayer?.error??'',meters:pdPlayer?.meters};}
let context, master, compressor, timer, groupMix, pauseTimer;
let analyzers=[],meterBuffers=[],meterPeaks=[-100,-100],meterTime=0;
export function readLevels(){
    if((!playing&&!(context?.currentTime<cueUntil))||muted||context?.state!=='running')return [-100,-100,-100,-100];
    const rms=[-100,-100],peak=[-100,-100],now=context.currentTime,dt=Math.max(0,now-meterTime);
    analyzers.forEach((node,i)=>{
        const data=meterBuffers[i];node.getFloatTimeDomainData(data);let energy=0,max=0;
        for(const value of data){energy+=value*value;max=Math.max(max,Math.abs(value));}
        const db=v=>Math.max(-100,20*Math.log10(Math.max(1e-5,v)));
        rms[i]=db(Math.sqrt(energy/data.length));peak[i]=Math.max(db(max),meterPeaks[i]-60*dt);
    });meterPeaks=peak;meterTime=now;return [...rms,...peak];
}
let notes = new Float32Array(), duration = 0, cursor = 0, offset = 0, started = 0;
let playing = false, requested = false, muted = false, volume = 0.4, message = '',cueUntil=0;
let generation = 0;
let transpose = 0;
export function setTranspose(value) {
    transpose = Math.max(-12, Math.min(12, value));
    pdPlayer?.transpose(transpose);
    for (const voice of voices) voice.osc.frequency.setTargetAtTime(440 * 2 ** ((voice.key + transpose - 69) / 12), context.currentTime, 0.01);
}
let stride = 6, allowedParts = null, networkMode = false;
const epoch = Date.now(), monotonicStart = globalThis.performance?.now() ?? 0;
export function networkNow() { return epoch + (globalThis.performance?.now() ?? monotonicStart) - monotonicStart; }
export function networkStartPending() {return !!(playing && context && (context.currentTime < started || pdPlayer?.meters.catchingUp));}
// Same bounded controller as session::DriftSlew. No oscillator frequency changes.
export class DriftSlew {
    constructor(){this.reset();}
    reset(){this.errors=[];this.age=0;this.adjustment=0;this.target=0;}
    observe(error){
        if(!Number.isFinite(error)||Math.abs(error)>250){this.errors=[];this.target=0;return;}
        this.age=0;this.errors.push(error);if(this.errors.length>5)this.errors.shift();
        if(this.errors.length<3)return;
        const sorted=[...this.errors].sort((a,b)=>a-b),e=sorted[Math.floor(sorted.length/2)];
        const outside=Math.max(0,Math.abs(e)-2)*Math.sign(e);
        this.target=Math.max(-0.002,Math.min(0.002,-outside/10000));
    }
    advance(seconds){
        if(!Number.isFinite(seconds)||seconds<0)return 1+this.adjustment;
        this.age+=seconds;if(this.age>2){this.target=0;this.errors=[];}
        const limit=0.001*seconds;
        this.adjustment+=Math.max(-limit,Math.min(limit,this.target-this.adjustment));
        return 1+this.adjustment;
    }
}
const driftSlew=new DriftSlew();
let transportAnchorTime=0,transportAnchorPosition=0,transportRate=1,lastSlewTime=0,gateRefreshAt=0,gateNeedsRefresh=false,networkIntervals=null,gatePlan=null;
function scoreTime(audioTime){
    const dt=audioTime-transportAnchorTime;
    // Do not extrapolate a stale correction indefinitely after a stalled scheduler.
    return transportAnchorPosition+dt+(transportRate-1)*(dt<0?dt:Math.min(dt,2));
}
function scoreAudioTime(score){return transportAnchorTime+(score-transportAnchorPosition)/transportRate;}
function resetTransportSlew(){driftSlew.reset();transportRate=1;networkIntervals=null;gatePlan=null;gateRefreshAt=0;gateNeedsRefresh=false;}
function gateGainAt(score){
    let gain=0;
    for(let i=0;i<networkIntervals.length;i+=2){
        const a=networkIntervals[i],b=networkIntervals[i+1];
        if(score>=a&&score<b)gain=Math.max(0,Math.min(1,(score-a)/.003,(b-score)/.003));
    }
    return gain;
}
function refreshNetworkGates(from){
    if(!networkIntervals)return;
    const ramp=.003,after=from+ramp;
    if(groupMix.gain.cancelAndHoldAtTime){groupMix.gain.cancelAndHoldAtTime(from);}
    else {
        groupMix.gain.cancelScheduledValues(from);
        const old=gatePlan?gatePlan.position+(from-gatePlan.audio)*gatePlan.rate:scoreTime(from);
        groupMix.gain.linearRampToValueAtTime(gateGainAt(old),from);
    }
    groupMix.gain.linearRampToValueAtTime(gateGainAt(scoreTime(after)),after);
    for(let i=0;i<networkIntervals.length;i+=2){
        const begin=scoreAudioTime(networkIntervals[i]),end=scoreAudioTime(networkIntervals[i+1]);
        if(end<=after)continue;
        const edge=Math.min(ramp,(end-begin)/2);
        if(begin>=after){groupMix.gain.setValueAtTime(0,begin);groupMix.gain.linearRampToValueAtTime(1,begin+edge);}
        if(Number.isFinite(end)){if(end-edge>after)groupMix.gain.setValueAtTime(1,end-edge);groupMix.gain.linearRampToValueAtTime(0,end);}
    }
    gatePlan={audio:transportAnchorTime,position:transportAnchorPosition,rate:transportRate};
}

function advanceNetworkClock(){
    if(!networkMode||!playing||pauseTimer!=null||context.currentTime<started)return;
    const now=context.currentTime,dt=Math.max(0,now-lastSlewTime),pos=scoreTime(now),oldRate=transportRate;
    transportRate=driftSlew.advance(dt);transportAnchorPosition=pos;transportAnchorTime=now;lastSlewTime=now;
    pdPlayer?.transport(now,pos,true,false,transportRate);
    if(Math.abs(oldRate-transportRate)>1e-12)gateNeedsRefresh=true;
    if(now>=gateRefreshAt&&gateNeedsRefresh){
        refreshNetworkGates(now+0.12);gateRefreshAt=now+0.5;gateNeedsRefresh=false;
    }
}
export function observeNetworkDrift(error){
    if(!networkMode||!playing||!networkAudioReady()||networkStartPending()||pauseTimer!=null)return;
    advanceNetworkClock();driftSlew.observe(error);
}
const voices = new Set();
function position() { return Math.max(0, Math.min(duration, (playing ? (networkMode ? scoreTime(context.currentTime) : offset + context.currentTime - started) : offset))); }
function silence() {
    pdPlayer?.clear();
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
    pdPlayer?.setActive(false);
    pdPlayer?.transport(context?.currentTime??0,offset,false);
    resetTransportSlew();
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
    analyzers=[];meterBuffers=[];
    if(context.createAnalyser&&context.createChannelSplitter){
        const splitter=context.createChannelSplitter(2);compressor.connect(splitter);
        for(let i=0;i<2;i++){const analyzer=context.createAnalyser();analyzer.fftSize=2048;analyzer.smoothingTimeConstant=0;splitter.connect(analyzer,i);analyzers.push(analyzer);meterBuffers.push(new Float32Array(2048));}
    }
    master.connect(compressor); compressor.connect(context.destination); gain();
    pdStarting=null;pdPlayer?.dispose();pdPlayer=undefined;
    context.onstatechange = () => {
        if (playing && context.state !== 'running') {
            stop(false); message = 'Audio interrupted; tap Play to resume';
        }
    };
}
function note(at, length, channel, key, velocity, program) {
    if(playbackBackend==='pd'){
        if(!pdPlayer?.ready)throw new Error('Pure Data is still loading');
        pdPlayer.note(at,length,channel,key,velocity,program);return;
    }
    synthNote(at,length,channel,key,velocity,program,groupMix);
}
function synthNote(at,length,channel,key,velocity,program,destination){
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
    osc.connect(envelope); envelope.connect(destination);
    const voice = {osc, key, gain: envelope}; voices.add(voice);
    osc.onended = () => { voices.delete(voice); osc.disconnect(); envelope.disconnect(); };
    osc.start(at); osc.stop(at + length + 0.3);
}
export function playCue(data){
    try{
        init();const ready=context.resume();
        void ready.then(()=>{const at=context.currentTime;for(let i=0;i+5<data.length;i+=6){synthNote(at+data[i],data[i+1],...data.subarray(i+2,i+6),master);cueUntil=Math.max(cueUntil,at+data[i]+data[i+1]+.3);}}).catch(e=>{message='Audio: '+e.message;});
    }catch(e){message='Audio: '+e.message;}
}
function schedule() {
    if (!playing) return;
    advanceNetworkClock();
    if (context.currentTime + 0.12 < started) return;
    const now = Math.max(offset, networkMode ? scoreTime(context.currentTime) : offset + context.currentTime - started);
    if (now >= duration) { stop(!networkMode); offset = duration; message = 'Finished'; return; }
    while (cursor < notes.length && notes[cursor] <= now + 0.12*(networkMode?transportRate:1)) {
        const start = notes[cursor], end = start + notes[cursor + 1];
        if (end > now && (!allowedParts || allowedParts.has(notes[cursor + 6]))) {
            const at = Math.max(context.currentTime, networkMode?scoreAudioTime(Math.max(start,offset)):started + Math.max(start,offset) - offset);
            note(at, (end - Math.max(start, now))/(networkMode?transportRate:1), ...notes.subarray(cursor + 2, cursor + 6));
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
    try { init(); if(playbackBackend==='pd')void preparePd().catch(e=>{message='Pd: '+e.message;}); context.resume().catch(e => {message='Audio: '+e.message;}); return ''; }
    catch (e) { return e.message; }
}
function pdReady(){return !!pdPlayer?.ready&&pdPlayer.songId===pdSong&&pdPlayer.assetHash===pdAssetHash;}
export function networkAudioReady() { return (playbackBackend!=='pd'||pdReady()) && context?.state === 'running'; }
function outputTime(atMs) {
    const ts=context.getOutputTimestamp?.();
    if (ts?.contextTime > 0 && ts.performanceTime > 0) {
        return ts.contextTime + ((globalThis.performance.now() + atMs - networkNow()) - ts.performanceTime)/1000;
    }
    return context.currentTime + (atMs-networkNow())/1000 - (context.outputLatency ?? context.baseLatency ?? 0);
}
export function scheduleNetworkSong(data, seconds, atMs, parts, intervals, positionSeconds=0, running=true) {
    if(playbackBackend==='pd'&&context?.state==='running'&&!pdReady()){
        const song=pdSong,attempt=generation;
        void preparePd().then(()=>{if(song===pdSong&&attempt===generation)scheduleNetworkSong(data,seconds,atMs,parts,intervals,positionSeconds,running);}).catch(e=>{message='Pd: '+e.message;});
        return 0;
    }

    if (!networkAudioReady()) {message='Tap Join groups to enable audio';return NaN;}
    stop(false); resetTransportSlew(); notes=data; duration=seconds; stride=7; allowedParts=new Set(parts); networkMode=true;
    offset=Math.max(0,Math.min(seconds,positionSeconds));cursor=0;started=outputTime(atMs);
    transportAnchorTime=started;transportAnchorPosition=offset;lastSlewTime=started;networkIntervals=intervals;gatePlan={audio:started,position:offset,rate:1};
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
        if(Number.isFinite(b)){groupMix.gain.setValueAtTime(1,b-ramp);groupMix.gain.linearRampToValueAtTime(0,b);}
    }
    playing=true;requested=false;message='Group playback';
    pdPlayer?.setActive(playbackBackend==='pd');
    pdPlayer?.transport(started,offset,true,true);
    schedule();timer=setInterval(schedule,25);
    return late*1000;
}
export function pauseNetworkAt(atMs) {
    if (!playing) return 0;
    advanceNetworkClock();
    const at=outputTime(atMs),atPosition=Math.max(0,scoreTime(at));
    pdPlayer?.transport(at,atPosition,false);
    groupMix.gain.cancelScheduledValues(Math.max(context.currentTime,at));
    groupMix.gain.setValueAtTime(0,Math.max(context.currentTime,at));
    clearTimeout(pauseTimer);
    pauseTimer=setTimeout(()=>{stop(false);offset=atPosition;message='Paused by host';},Math.max(0,(at-context.currentTime)*1000));
    return Math.max(0,context.currentTime-at)*1000;
}
export function heardPosition() {return playing ? Math.max(offset,Math.min(duration,scoreTime(outputTime(networkNow())))) : offset;}
export function stopNetworkAudio() {stop(false);resetTransportSlew();allowedParts=null;networkMode=false;if(groupMix){groupMix.gain.cancelScheduledValues(0);groupMix.gain.setValueAtTime(1,context.currentTime);}}
export function chooseNetworkEndpoint(edit=false) {
    let previous='';try {previous=localStorage.getItem('emidi-browser-endpoint')||'';}catch(_){}
    const supplied=typeof location!=='undefined' ? (new URLSearchParams(location.hash.slice(1)).get('music') || new URLSearchParams(location.search).get('music')) : null;
    const endpoint=(!edit && supplied) || globalThis.prompt?.('Paste the browser join URL copied from a native viewer',previous||supplied||'');
    if (!endpoint) return '';
    let value=endpoint.trim(),native='';
    try {const parsed=new URL(value),fields=new URLSearchParams(parsed.hash.slice(1));const supplied=fields.get('music') || parsed.searchParams.get('music');if(supplied){value=supplied;native=fields.get('native')||'';}}catch(_){}
    if (!/^wss?:\/\//.test(value)) {message='Join URL must start with ws:// or wss://';return '';}
    try {localStorage.setItem('emidi-browser-endpoint',value);}catch(_){}
    // Replace a stale fragment after Connection… so later Join clicks use the repair.
    if (typeof location !== 'undefined' && globalThis.history?.replaceState) {
        const page=new URL(location.href);
        page.searchParams.delete('music');
        const fragment=new URLSearchParams(page.hash.slice(1));
        if(native)fragment.set('native',native);else if(fragment.get('music')!==value)fragment.delete('native');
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
        context.resume().then(async () => {
            if(playbackBackend==='pd')await preparePd();
            if (!requested || attempt !== generation) return;
            if (context.state !== 'running') { requested = false; message = 'Tap Play to enable audio'; return; }
            if (offset >= duration) offset = 0;
            started = context.currentTime; cursor = 0; playing = true; requested = false; message = 'Playing';
            pdPlayer?.setActive(playbackBackend==='pd');
            pdPlayer?.transport(started,offset,true);
            schedule(); timer = setInterval(schedule, 25);
        }).catch(error => {
            if (attempt === generation) { requested = false; message = 'Audio: ' + error.message; }
        });
    } catch (error) { requested = false; message = 'Audio: ' + error.message; }
}
export function setMuted(value) { muted = value; gain(); }
export function setVolume(value) { volume = Math.max(0, Math.min(1, value)); gain(); }
function clock(seconds) { return Number.isFinite(seconds)?Math.floor(seconds / 60) + ':' + String(Math.floor(seconds % 60)).padStart(2, '0'):'live'; }
export function readState() {
    return [playing || requested, message + (duration ? ' ' + clock(position()) + ' / ' + clock(duration) : '')+(pdPlayer?.meters.catchingUp?' · catching up Pd':''), voices.size];
}
if (typeof document !== 'undefined') document.addEventListener('visibilitychange', () => {
    // A joined score must keep its clock and sound when another tab is active.
    if (document.hidden && !networkMode && (playing || requested)) { stop(); message = 'Paused'; }
});
if (typeof addEventListener !== 'undefined') addEventListener('pagehide', () => {
    stop(false); context?.close().catch(() => {});
});
