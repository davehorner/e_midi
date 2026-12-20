import {test,afterEach} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
let moduleId=0;
const liveSockets=new Set();
afterEach(()=>{for(const socket of liveSockets)socket.close();liveSockets.clear();});
async function fixture(options={}){
    const writes=[],messages=[],errors=[];let listener,disconnected=0,requests=0;
    const tx={addEventListener(_,fn){listener=fn;},removeEventListener(){listener=null;},async startNotifications(){}};
    const emit=bytes=>listener?.({target:{value:new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength)}});
    let busy=options.busyWrites||0;
    const rx={async writeValueWithResponse(bytes){
        if(busy-->0)throw new DOMException('GATT operation already in progress.','NetworkError');
        bytes=Uint8Array.from(bytes);writes.push(bytes);
        if(bytes[0]===5){
            if(options.rejectClock)throw new Error('Clock write timed out');
            if(options.dropClock)return;
            const t0=globalThis.__bleNow,seq=new DataView(bytes.buffer).getUint16(5,true),channel=new DataView(bytes.buffer).getUint32(1,true);
            globalThis.__bleNow+=3;
            const response=new Uint8Array(19),v=new DataView(response.buffer);
            v.setUint8(0,6);v.setUint32(1,channel,true);v.setUint16(5,seq,true);v.setFloat64(7,t0+50001,true);v.setUint32(15,500,true);emit(response);
        }
    }};
    rx.uuid='770e3201-65ba-44cc-9e24-816dba9222c0';tx.uuid='770e3202-65ba-44cc-9e24-816dba9222c0';
    const device=new EventTarget();device.id='test-host';device.gatt={connected:false,disconnect(){disconnected++;this.connected=false;},async connect(){this.connected=true;return {disconnect(){disconnected++;},async getPrimaryService(){throw new Error('Filtered discovery must not reuse a partial Windows cache');},async getPrimaryServices(){if(options.hangDiscovery)await new Promise(()=>{});return [{uuid:'00001800-0000-1000-8000-00805f9b34fb'},{uuid:'770e3200-65ba-44cc-9e24-816dba9222c0',async getCharacteristics(){if(options.discoveryError)throw new DOMException('No Characteristics matching UUID','NotFoundError');return [tx,rx];}}];}};}};
    globalThis.location=new URL(options.page??'http://localhost:8080/');
    let probes=0;
    Object.defineProperty(globalThis,'navigator',{configurable:true,value:{platform:options.desktop||options.invalidBridge||options.page?'Win32':undefined,bluetooth:{requestDevice(options){requests++;assert.equal(options.filters.length,1);return Promise.resolve(device);}}}});
    let bridgeSocket;
    if(options.desktop||options.invalidBridge||options.page){
        if(options.noBluetooth)delete navigator.bluetooth;
        globalThis.fetch=async (url,settings)=>{
            probes++;
            assert.match(url,/^http:\/\/127\.0\.0\.1:1763[1-5]\/e-midi\/ble\/v1$/);
            assert.equal(settings.redirect,'error');
            return {ok:true,async json(){return {protocol:'e-midi-ble-bridge-v1',devices:url.includes(':17631/')?[{id:'desktop-test',name:'Android host',endpoint:options.invalidBridge?'ws://untrusted.example/ble/'+ '1'.repeat(64):'ws://127.0.0.1:45678/ble/'+ '1'.repeat(64)}]:[]};}};
        };
    }
    let heldLocks=0;
    if(options.useLocks)navigator.locks={async request(_,options,run){assert.ok(options.signal);heldLocks++;try{return await run();}finally{heldLocks--;}}};
    globalThis.isSecureContext=true;globalThis.__bleNow=1000;
    globalThis.ErrorEvent??=class extends Event{constructor(type,options){super(type);this.message=options.message;}};
    globalThis.WebSocket=class{constructor(){throw new Error('BLE clock must not open a WebSocket');}};
    if(options.desktop)globalThis.WebSocket=class{
        constructor(endpoint){assert.match(endpoint,/^ws:\/\/127.0.0.1:/);bridgeSocket=this;queueMicrotask(()=>this.onopen?.());}
        send(text){const packet=JSON.parse(text);writes.push(Uint8Array.from(packet.bytes));queueMicrotask(()=>this.onmessage?.({data:JSON.stringify({ack:packet.id,ok:true})}));}
        close(){if(this.closed)return;this.closed=true;this.onclose?.();}
    };
    let source=(await readFile(new URL('../src/ble_transport.js',import.meta.url),'utf8')).replace("import {networkNow} from './browser_audio.js';","const networkNow=()=>globalThis.__bleNow;");
    if(options.hangDiscovery)source=source.replace('timeout=10000','timeout=20');
    const module=await import('data:text/javascript;base64,'+Buffer.from(source+'\n//'+moduleId++).toString('base64'));
    const socket=module.bleSessionSocket();liveSockets.add(socket);socket.onmessage=e=>messages.push(JSON.parse(e.data));
    socket.onerror=e=>errors.push(e.message);
    const deadline=Date.now()+1500;
    while(Date.now()<deadline&&socket.readyState===0){
        if(module.bleBridgeSelectionPending()){const devices=JSON.parse(module.bleBridgeDevicesJson());assert.deepEqual(devices,[{id:'desktop-test',name:'Android host'}]);module.selectBleBridge(options.cancelSelection?'':devices[0].id);}
        await new Promise(r=>setTimeout(r,5));
    }
    assert.equal(socket.readyState,options.discoveryError||options.hangDiscovery||options.cancelSelection?3:1);assert.equal(requests,options.desktop?0:1);
    return {socket,writes,messages,errors,emit,device,module,bridgeSocket,probes,heldLocks:()=>heldLocks,disconnected:()=>disconnected};
}
const settle=()=>new Promise(r=>setTimeout(r,10));
test('public and LAN pages use Web Bluetooth without any loopback requests',async()=>{
    for(const page of ['https://example.com/','https://192.168.1.9/','https://localhost.example/','https://example.com/?host=127.0.0.1']){
        const f=await fixture({page});
        assert.equal(f.probes,0);
        assert.equal(f.writes[0][0],7);
        f.socket.close();
    }
});
test('only local pages probe the desktop bridge over HTTP',async()=>{
    for(const page of ['http://localhost:8080/','http://127.0.0.1/','http://[::1]:8000/','https://localhost/']){
        const f=await fixture({desktop:true,page});
        assert.equal(f.probes,5);
        f.socket.close();
    }
});
test('desktop BLE picker works without Web Bluetooth and forwards the same compact clock',async()=>{
    const f=await fixture({desktop:true,noBluetooth:true});assert.equal(f.writes[0][0],7);
    f.socket.send(JSON.stringify({type:'ping',node:'browser',host:'android',t0:999}));await settle();
    const probe=f.writes.find(bytes=>bytes[0]===5),reply=new Uint8Array(19),view=new DataView(reply.buffer);
    view.setUint8(0,6);view.setUint32(1,f.socket.channel,true);view.setUint16(5,new DataView(probe.buffer).getUint16(5,true),true);view.setFloat64(7,51001,true);view.setUint32(15,500,true);
    globalThis.__bleNow=1003;f.bridgeSocket.onmessage({data:JSON.stringify({frame:Array.from(reply)})});
    assert.deepEqual(f.messages,[{type:'pong',node:'browser',host:'android',t0:1000,t1:51001,t2:51001.5}]);
    f.socket.close();assert.equal(f.bridgeSocket.closed,true);
});
test('closing the last desktop BLE page does not require a browser GATT session to reopen',async()=>{
    const first=await fixture({desktop:true,noBluetooth:true});first.socket.close();
    const reloaded=await fixture({desktop:true,noBluetooth:true});assert.equal(reloaded.socket.readyState,1);assert.notEqual(first.socket.channel,reloaded.socket.channel);reloaded.socket.close();
});
test('desktop BLE picker cancellation cleans up without pairing another device',async()=>{
    const f=await fixture({desktop:true,cancelSelection:true});assert.match(f.errors[0],/cancelled/);assert.equal(f.writes.length,0);
});
test('discovery cannot redirect the BLE transport to a non-loopback server',async()=>{
    const f=await fixture({invalidBridge:true});assert.equal(f.writes[0][0],7);f.socket.close();
});
test('shared GATT contention retries the handshake without dropping the client',async()=>{
    const f=await fixture({busyWrites:2});
    assert.equal(f.writes[0][0],7);assert.equal(f.errors.length,0);f.socket.close();
});
test('BLE probes fit minimum ATT MTU and synthesize the shared four-timestamp clock packet',async()=>{
    const f=await fixture();
    f.socket.send(JSON.stringify({type:'ping',node:'browser',host:'android',t0:999}));await settle();
    const probe=f.writes.find(b=>b[0]===5);assert.equal(probe.length,7);
    assert.equal(f.messages.length,1);assert.deepEqual(f.messages[0],{type:'pong',node:'browser',host:'android',t0:1000,t1:51001,t2:51001.5});
    const identity=new TextDecoder().decode(Uint8Array.from(f.writes.filter(b=>b[0]===4).flatMap(b=>[...b.subarray(5)])));
    assert.equal(JSON.parse(identity).node,'browser');
    f.socket.send(JSON.stringify({type:'request',node:'browser',host:'android',request:1,command:{action:'play',index:15}}));await settle();
    assert.ok(f.writes.every(b=>b.length<=20));f.socket.close();await settle();assert.equal(f.disconnected(),0);assert.equal(f.writes.at(-1)[0],8);
});
test('leave and rejoin reuse the live GATT session without rediscovery',async()=>{
    const f=await fixture();f.socket.close();await settle();
    assert.equal(f.disconnected(),0);assert.equal(f.writes.at(-1)[0],8);
    f.device.gatt.connect=()=>{throw new Error('Windows session must remain live');};
    const socket=f.module.bleSessionSocket();
    for(let i=0;i<30&&socket.readyState===0;i++)await new Promise(r=>setTimeout(r,5));
    assert.equal(socket.readyState,1);assert.notEqual(socket.channel,f.socket.channel);
    assert.equal(f.writes.at(-1)[0],7);socket.close();await settle();
    assert.equal(f.disconnected(),0);
});
test('a hung discovery releases its cross-tab lock after the timeout',async()=>{
    const f=await fixture({hangDiscovery:true,useLocks:true});await settle();
    assert.match(f.errors[0],/service discovery timed out/);
    assert.equal(f.heldLocks(),0);assert.ok(f.disconnected()>0);
});
test('physical disconnect closes a session that reused cached characteristics',async()=>{
    const f=await fixture();f.socket.close();await settle();
    const socket=f.module.bleSessionSocket();
    for(let i=0;i<30&&socket.readyState===0;i++)await new Promise(r=>setTimeout(r,5));
    assert.equal(socket.readyState,1);
    f.device.gatt.connected=false;f.device.dispatchEvent(new Event('gattserverdisconnected'));
    assert.equal(socket.readyState,3);assert.ok(f.disconnected()>0);
});
test('session fragments reassemble but fragmented JSON never supplies the clock estimate',async()=>{
    const f=await fixture();
    const control={type:'control',host:'android',sequence:1,index:15,at:52000,position_ms:0};
    const bytes=new TextEncoder().encode(JSON.stringify(control)+'\n'+JSON.stringify({type:'pong',t0:1,t1:2,t2:3})+'\n');
    for(let i=0;i<bytes.length;i+=15){const frame=new Uint8Array(Math.min(15,bytes.length-i)+5);frame[0]=4;new DataView(frame.buffer).setUint32(1,f.socket.channel,true);frame.set(bytes.subarray(i,i+15),5);f.emit(frame);}
    assert.deepEqual(f.messages,[control]);f.socket.close();
});
test('missed replies keep probing without disconnecting or growing the queue',async()=>{
    const options={dropClock:true};
    const f=await fixture(options);
    const channel=f.socket.channel;
    f.socket.send(JSON.stringify({type:'ping',node:'browser',host:'android',t0:1}));
    await settle();
    for(let i=0;i<24;i++){
        globalThis.__bleNow+=500;
        f.socket.checkClock();
        await settle();
    }
    assert.equal(f.messages.length,0);
    assert.ok(f.socket.pending.size<=5);
    assert.equal(f.socket.readyState,1);
    assert.equal(f.disconnected(),0);
    assert.equal(f.writes.filter(b=>b[0]===7).length,1);
    options.dropClock=false;
    f.socket.checkClock();await settle();
    assert.equal(f.messages.at(-1).type,'pong');
    assert.equal(f.socket.channel,channel);
    assert.deepEqual(f.errors,[]);
});
test('a suspended tab rebinds the same channel before probing an expired host slot',async()=>{
    const f=await fixture();
    f.socket.send(JSON.stringify({type:'ping',node:'browser',host:'android',t0:1}));
    await settle();
    const n=f.writes.length;
    globalThis.__bleNow+=53000;
    f.socket.checkClock();await settle();
    const resumed=f.writes.slice(n);
    assert.equal(resumed[0][0],7);
    assert.equal(new DataView(resumed[0].buffer).getUint32(1,true),f.socket.channel);
    const ping=JSON.parse(Buffer.concat(resumed.filter(b=>b[0]===4).map(b=>b.slice(5))).toString());
    assert.equal(ping.node,'browser');
    assert.equal(resumed.at(-1)[0],5);
    assert.equal(f.messages.filter(m=>m.type==='pong').length,2);
    assert.equal(f.disconnected(),0);
});
test('clock write failure retries on a live link and a real disconnect still closes',async()=>{
    const options={rejectClock:true};
    const f=await fixture(options);
    f.socket.send(JSON.stringify({type:'ping',node:'browser',host:'android',t0:1}));
    await settle();
    assert.equal(f.socket.readyState,1);
    assert.equal(f.socket.pending.size,0);
    options.rejectClock=false;
    f.socket.checkClock();await settle();
    assert.equal(f.messages.at(-1).type,'pong');
    f.device.gatt.connected=false;
    f.device.dispatchEvent(new Event('gattserverdisconnected'));
    assert.equal(f.socket.readyState,3);
});
test('transport probes keep running without renderer or Rust polling',async()=>{
    const f=await fixture();
    f.socket.send(JSON.stringify({type:'ping',node:'background',host:'android',t0:1}));await settle();
    const before=f.writes.filter(b=>b[0]===5).length;
    await new Promise(r=>setTimeout(r,550));
    assert.ok(f.writes.filter(b=>b[0]===5).length>before);
    assert.equal(f.socket.readyState,1);f.socket.close();
});
test('malformed clock frames close the BLE session',async()=>{
    const f=await fixture();let error;f.socket.onerror=e=>error=e.message;
    const frame=new Uint8Array(6);frame[0]=6;new DataView(frame.buffer).setUint32(1,f.socket.channel,true);
    f.emit(frame);assert.equal(f.socket.readyState,3);assert.match(error,/clock response/);
});
test('missing characteristics explain how to release a busy host and clean up GATT',async()=>{
    const f=await fixture({discoveryError:true});
    assert.match(f.errors[0],/unavailable/);
    assert.match(f.errors[0],/current build/);
    assert.ok(f.disconnected()>0);
    assert.equal(f.socket.readyState,3);
});
test('simultaneous clients ignore foreign fragments and clock replies on shared notifications',async()=>{
    const a=await fixture(),b=await fixture();assert.notEqual(a.socket.channel,b.socket.channel);
    assert.equal(a.writes[0][0],7);assert.equal(b.writes[0][0],7);
    const send=(channel,text)=>{
        const data=new TextEncoder().encode(JSON.stringify(text)+'\n');
        for(let i=0;i<data.length;i+=15){const frame=new Uint8Array(Math.min(15,data.length-i)+5);frame[0]=4;new DataView(frame.buffer).setUint32(1,channel,true);frame.set(data.subarray(i,i+15),5);a.emit(frame);b.emit(frame);}
    };
    send(a.socket.channel,{type:'control',sequence:11});send(b.socket.channel,{type:'control',sequence:22});
    assert.deepEqual(a.messages,[{type:'control',sequence:11}]);assert.deepEqual(b.messages,[{type:'control',sequence:22}]);
    const foreign=new Uint8Array(19);foreign[0]=6;new DataView(foreign.buffer).setUint32(1,b.socket.channel,true);a.emit(foreign);
    assert.equal(a.socket.readyState,1);assert.equal(a.messages.length,1);
    a.socket.close();send(b.socket.channel,{type:'progress',sequence:22});assert.equal(b.messages.length,2);b.socket.close();
});

test('a missing host announcement discards a stale GATT cache and retries with fresh discovery',async()=>{
    const f=await fixture();
    globalThis.__bleNow+=11000;
    f.socket.checkClock();
    assert.match(f.errors[0],/No host announcement/);
    assert.equal(f.disconnected(),1);
    let attempts=0;
    const connect=f.device.gatt.connect.bind(f.device.gatt);
    f.device.gatt.connect=()=>{attempts++;return connect();};
    const retry=f.module.bleSessionSocket();liveSockets.add(retry);
    await settle();
    assert.equal(attempts,1);
    assert.equal(retry.readyState,1);
    assert.notEqual(retry.channel,f.socket.channel);
});
test('Android releases the physical link only after its last local client leaves',async()=>{
    const f=await fixture();
    navigator.userAgent='Chrome Android';
    const second=f.module.bleSessionSocket();liveSockets.add(second);
    await settle();
    assert.equal(second.readyState,1);
    f.socket.close();await settle();
    assert.equal(f.disconnected(),0);
    assert.equal(f.writes.at(-1)[0],8);
    second.close();
    assert.equal(f.disconnected(),1);
});
