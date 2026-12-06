import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';

test('bounded playback, pause/resume, volume, and song replacement', async () => {
    let tick, ctx, starts = 0;
    const param = () => ({value: 0, setTargetAtTime(v) {this.value=v;}, setValueAtTime() {}, linearRampToValueAtTime() {}, exponentialRampToValueAtTime() {}});
    const node = () => ({gain:param(), frequency:param(), connect() {}, disconnect() {}, start() {}, stop() {}});
    globalThis.AudioContext = class {
        constructor() {ctx=this; this.currentTime=0; this.state='suspended'; this.destination={};}
        createGain() { const n=node(); this.master ??= n; return n; }
        createDynamicsCompressor() {return node();}
        createOscillator() {return node();}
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
