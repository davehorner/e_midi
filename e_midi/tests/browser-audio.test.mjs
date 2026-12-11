import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';

test('connection coin mixes locally without changing the score clock',async()=>{
    let context,tick;const oscillators=[],gains=[];
    const param=()=>({value:1,setTargetAtTime(v){this.value=v;},setValueAtTime(){},linearRampToValueAtTime(){},exponentialRampToValueAtTime(){}});
    const node=()=>({gain:param(),frequency:param(),connect(destination){this.destination=destination;},disconnect(){},start(at){this.at=at;},stop(){}});
    globalThis.AudioContext=class{constructor(){context=this;this.currentTime=0;this.state='running';this.destination={};}createGain(){const value=node();gains.push(value);return value;}createDynamicsCompressor(){return node();}createOscillator(){const value=node();oscillators.push(value);return value;}async resume(){this.state='running';}async suspend(){this.state='suspended';}};
    globalThis.setInterval=f=>{tick=f;return 1;};globalThis.clearInterval=()=>{tick=undefined;};
    const source=await readFile(new URL('../src/browser_audio.js',import.meta.url),'utf8');
    const audio=await import('data:text/javascript;base64,'+Buffer.from(source+'\n//coin-test').toString('base64'));
    audio.loadSong(new Float32Array([10,1,0,60,100,0]),20);audio.togglePlayback();await Promise.resolve();
    context.currentTime=3;const before=audio.heardPosition(),scheduler=tick;
    audio.playCue(new Float32Array([0,.1,0,84,110,0]));await Promise.resolve();
    assert.ok(Math.abs(audio.heardPosition()-before)<.001);assert.equal(tick,scheduler);assert.equal(audio.readState()[0],true);
    assert.equal(oscillators.at(-1).at,3);assert.equal(gains.at(-1).destination,gains[0],'Cue bypasses group gates and obeys the master gain');
    audio.setMuted(true);assert.equal(gains[0].gain.value,0);audio.togglePlayback();
});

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
    let visibility;
    globalThis.document={hidden:false,addEventListener(name,fn){if(name==='visibilitychange')visibility=fn;}};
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
    document.hidden=true;visibility();
    assert.equal(audio.readState()[0],true,'changing tabs preserves a joined score');
    assert.equal(ctx.state,'running');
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
    delete globalThis.document;
});

test('drift controller rejects spikes, limits slew, converges and expires',async()=>{
    const source=await readFile(new URL('../src/browser_audio.js',import.meta.url),'utf8');
    const {DriftSlew}=await import('data:text/javascript;base64,'+Buffer.from(source+'\n//drift-policy-test').toString('base64'));
    const s=new DriftSlew();for(const e of [20,20,-200,20,20])s.observe(e);
    assert.equal(s.advance(0),1);assert.ok(Math.abs(s.advance(.5)-.9995)<1e-10);
    for(let n=0;n<10;n++){s.observe(250);assert.ok(s.advance(.5)>=.998);}
    s.advance(2.1);assert.equal(s.advance(2.1),1);
    for(const e of [NaN,Infinity,251]){s.observe(e);assert.equal(s.advance(1),1);}
    for(const skew of [-.0003,.0003]){
        s.reset();let local=0,nextReport=0;
        for(let n=0;n<120000;n++){
            const host=n*.001;if(host>=nextReport){s.observe((local-host)*1000);nextReport+=.5;}
            const step=.001*(1+skew)*s.advance(.001);assert.ok(step>.000997&&step<.001003);local+=step;
        }
        assert.ok(Math.abs(local-120)<.007);
    }
});

test('network drift slews future notes and group gates without pitch changes or restart',async()=>{
    const originalPerformance=globalThis.performance;let time=0,ctx,tick;const oscillators=[],gains=[];
    const param=()=>({value:1,events:[],cancelScheduledValues(t){this.events=this.events.filter(e=>e[1]<t);},setValueAtTime(v,t){this.value=v;this.events.push([v,t]);},linearRampToValueAtTime(v,t){this.events.push([v,t]);},exponentialRampToValueAtTime(){},setTargetAtTime(v){this.value=v;}});
    const node=()=>({gain:param(),frequency:param(),connect(){},disconnect(){},start(t){this.at=t;},stop(t){this.end=t;}});
    globalThis.performance={now:()=>time*1000};
    globalThis.AudioContext=class {
        constructor(){ctx=this;this.currentTime=0;this.state='suspended';this.outputLatency=0;this.destination={};}
        createGain(){const n=node();gains.push(n);return n;}
        createDynamicsCompressor(){return node();}
        createOscillator(){const n=node();oscillators.push(n);return n;}
        async resume(){this.state='running';} async suspend(){this.state='suspended';}
    };
    globalThis.setInterval=f=>{tick=f;return 1;};globalThis.clearInterval=()=>{};
    try {
        const source=await readFile(new URL('../src/browser_audio.js',import.meta.url),'utf8');
        const audio=await import('data:text/javascript;base64,'+Buffer.from(source+'\n//drift-integration-test').toString('base64'));
        audio.enableNetworkAudio();await Promise.resolve();
        const data=new Float32Array([0,8,0,60,100,0,1,5,.2,0,64,100,0,1]);
        audio.scheduleNetworkSong(data,10,audio.networkNow()+1000,new Float32Array([1]),new Float64Array([0,2,4,6]));
        let prior=0;
        for(let n=1;n<=260;n++){
            time=n*.025;ctx.currentTime=time;tick();
            if(n%20===0&&time>=1)audio.observeNetworkDrift(30);
            const p=audio.heardPosition();assert.ok(p>=prior,'transport never rewinds');assert.ok(p-prior<.026,'no seek-sized correction');prior=p;
        }
        assert.equal(oscillators.length,2,'existing voices are not restarted');
        assert.ok(oscillators[1].at>6.002&&oscillators[1].at<6.03,'ahead follower schedules the future note slightly later');
        assert.ok(Math.abs(oscillators[0].frequency.value-261.625565)<.001,'oscillator pitch stays unchanged');
        assert.ok(gains[1].gain.events.some(([v,t])=>v===1&&t>5.005&&t<5.03),'future group handoff follows the corrected score clock');
        audio.scheduleNetworkSong(data,10,audio.networkNow()+1000,new Float32Array([1]),new Float64Array([0,10]));
        assert.equal(audio.heardPosition(),0,'new transport clears the correction');
        time+=1;ctx.currentTime=time;tick();assert.ok(Math.abs(audio.heardPosition())<.001);
        audio.stopNetworkAudio();
    } finally {globalThis.performance=originalPerformance;}
});
