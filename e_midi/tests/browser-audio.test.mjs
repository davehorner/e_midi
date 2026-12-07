import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';

test('repairing a pairing link replaces the stale URL used by subsequent joins', async () => {
    const source=await readFile(new URL('../src/browser_audio.js',import.meta.url),'utf8');
    const audio=await import('data:text/javascript;base64,'+Buffer.from(source+'\n//pairing-test').toString('base64'));
    const old='ws://127.0.0.1:7448/?token=old';
    const fresh='ws://127.0.0.1:7448/?token=new';
    const url=new URL('http://127.0.0.1:8766/1-visible-dave/#music='+encodeURIComponent(old));
    globalThis.location=url;
    globalThis.history={replaceState(_,__,href){globalThis.location=new URL(href);}};
    globalThis.localStorage={getItem(){return old;},setItem(){}};
    globalThis.prompt=()=> 'http://127.0.0.1:8766/1-visible-dave/#music='+encodeURIComponent(fresh);
    try {
        assert.equal(audio.chooseNetworkEndpoint(true),fresh);
        assert.equal(audio.chooseNetworkEndpoint(false),fresh,'Join must not revert to the stale fragment');
    } finally {
        delete globalThis.location;delete globalThis.history;delete globalThis.localStorage;delete globalThis.prompt;
    }
});

test('bounded playback, pause/resume, volume, and song replacement', async () => {
    let tick, ctx, starts = 0;
    const oscillators=[];
    const param = () => ({value: 0, setTargetAtTime(v) {this.value=v;}, setValueAtTime() {}, linearRampToValueAtTime() {}, exponentialRampToValueAtTime() {}});
    const node = () => ({gain:param(), frequency:param(), connect() {}, disconnect() {}, start() {}, stop() {}});
    globalThis.AudioContext = class {
        constructor() {ctx=this; this.currentTime=0; this.state='suspended'; this.destination={};}
        createGain() { const n=node(); this.master ??= n; return n; }
        createDynamicsCompressor() {return node();}
        createOscillator() {const n=node(); oscillators.push(n); return n;}
        async resume() {this.state='running';}
        async suspend() {this.state='suspended';}
    };
    globalThis.setInterval = f => {starts++; tick=f; return 1;};
    globalThis.clearInterval = () => {tick=undefined;};
    const source = await readFile(new URL('../src/browser_audio.js', import.meta.url), 'utf8');
    const audio = await import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'));
    const notes = new Float32Array(Array.from({length:100}, () => [0,10,0,60,100,0]).flat());
    audio.loadSong(notes, 20);
    assert.equal(ctx, undefined, 'loading does not allocate an audio context');
    audio.togglePlayback(); await Promise.resolve();
    assert.equal(audio.readState()[0], true);
    assert.equal(audio.readState()[2], 32, 'polyphony stays bounded');
    const voice=oscillators.at(-1);
    const original=voice.frequency.value;
    audio.setTranspose(12);
    assert.ok(Math.abs(voice.frequency.value-original*2)<0.001,'an octave doubles an existing voice frequency');
    audio.setTranspose(-12);
    assert.ok(Math.abs(voice.frequency.value-original/2)<0.001);
    assert.equal(audio.readState()[0],true,'pitch changes preserve transport');
    audio.setTranspose(0);
    ctx.currentTime=5; tick();
    audio.togglePlayback();
    assert.match(audio.readState()[1], /Paused 0:05/);
    assert.equal(audio.readState()[2], 0);
    assert.equal(tick, undefined);
    audio.setVolume(0.7); audio.setMuted(true);
    assert.equal(ctx.master.gain.value, 0);
    audio.setMuted(false); assert.equal(ctx.master.gain.value, 0.7);
    audio.togglePlayback(); await Promise.resolve();
    ctx.currentTime=7; tick();
    assert.match(audio.readState()[1], /Playing 0:07/);
    audio.loadSong(new Float32Array([0,0.2,0,60,100,0]), 1);
    assert.equal(audio.readState()[0], false);
    assert.equal(audio.readState()[2], 0);
    audio.togglePlayback(); await Promise.resolve();
    ctx.currentTime=9; tick();
    assert.match(audio.readState()[1], /Finished/);
    assert.equal(tick, undefined);
    const before = starts;
    audio.togglePlayback(); audio.togglePlayback(); audio.togglePlayback();
    await Promise.resolve();
    assert.equal(starts, before + 1, 'stale resume promises cannot start duplicate schedulers');
    audio.togglePlayback();
});

test('network starts use the shared deadline, filter parts and schedule group gates', async () => {
    let ctx,tick,pauseCallback,started=[];
    const gains=[];
    const param=()=>({value:1,events:[],cancelScheduledValues(t){this.events=this.events.filter(e=>e[1]<t);},setValueAtTime(v,t){this.events.push([v,t]);},linearRampToValueAtTime(v,t){this.events.push([v,t]);},exponentialRampToValueAtTime(){},setTargetAtTime(){}});
    const node=()=>({gain:param(),frequency:param(),connect(){},disconnect(){},start(t){started.push(t);},stop(){}});
    globalThis.AudioContext=class {
        constructor(){ctx=this;this.currentTime=10;this.state='suspended';this.outputLatency=0;this.destination={};}
        createGain(){const n=node();gains.push(n);return n;}
        createDynamicsCompressor(){return node();}
        createOscillator(){return node();}
        async resume(){this.state='running';}
        async suspend(){this.state='suspended';}
    };
    globalThis.setInterval=f=>{tick=f;return 1;};globalThis.clearInterval=()=>{tick=undefined;};
    globalThis.setTimeout=f=>{pauseCallback=f;return 2;};globalThis.clearTimeout=()=>{};
    const source=await readFile(new URL('../src/browser_audio.js',import.meta.url),'utf8');
    const audio=await import('data:text/javascript;base64,'+Buffer.from(source+'\n//network-test').toString('base64'));
    assert.equal(audio.enableNetworkAudio(),'');await Promise.resolve();
    assert.equal(audio.networkAudioReady(),true);
    const data=new Float32Array([0,3,0,60,100,0,1,0,3,1,40,100,0,2]);
    const late=audio.scheduleNetworkSong(data,4,audio.networkNow()+2000,new Float32Array([1]),new Float64Array([0,1,2,3]));
    assert.equal(late,0);assert.equal(started.length,0,'no voice starts before the lookahead reaches the deadline');
    ctx.currentTime=11.91;tick();assert.equal(started.length,1,'only assigned score parts allocate voices');
    assert.ok(Math.abs(started[0]-12)<0.02);
    const events=gains[1].gain.events;
    assert.ok(events.some(([v,t])=>v===0 && Math.abs(t-13)<0.02),'silent at the end of the first turn');
    assert.ok(events.some(([v,t])=>v===1 && Math.abs(t-14.003)<0.02),'audible again at its later group cue');
    ctx.currentTime=12.5;assert.ok(Math.abs(audio.heardPosition()-0.5)<0.02);
    audio.pauseNetworkAt(audio.networkNow()+500);pauseCallback();assert.equal(audio.readState()[0],false);
    audio.stopNetworkAudio();assert.equal(audio.readState()[2],0);
    started=[];ctx.currentTime=20;
    audio.scheduleNetworkSong(data,4,audio.networkNow()+2000,new Float32Array([1]),new Float64Array([0,1,2,3]),1.5,true);
    assert.equal(started.length,0,'catch-up never starts old sustained notes before the deadline');
    assert.ok(Math.abs(audio.heardPosition()-1.5)<0.02);
    assert.equal(audio.networkStartPending(),true);
    ctx.currentTime=21.91;tick();
    assert.equal(started.length,1,'a note already sustaining at the target position is restored');
    assert.ok(Math.abs(started[0]-22)<0.03);
    assert.ok(gains[1].gain.events.some(([v,t])=>v===1 && Math.abs(t-22.503)<0.03),'group cues stay aligned to absolute score bars');
    ctx.currentTime=22.5;
    assert.equal(audio.networkStartPending(),false);
    assert.ok(Math.abs(audio.heardPosition()-2)<0.03);
    audio.scheduleNetworkSong(data,4,audio.networkNow()+2000,new Float32Array([1]),new Float64Array([0,4]),2.5,false);
    assert.equal(audio.readState()[0],false,'joining a paused host must not start music');
    assert.equal(audio.heardPosition(),2.5);
    assert.equal(audio.readState()[2],0);
});
