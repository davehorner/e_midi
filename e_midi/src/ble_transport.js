// BLE carries clock probes and the same timestamped session controls as LAN.
import {networkNow} from './browser_audio.js';
export const BLE_SERVICE='770e3200-65ba-44cc-9e24-816dba9222c0';
export const BLE_RX='770e3201-65ba-44cc-9e24-816dba9222c0';
export const BLE_TX='770e3202-65ba-44cc-9e24-816dba9222c0';

export function bleSessionSocket(){return new BleSessionSocket();}
let desktopChoice=null;
export function bleBridgeDevicesJson(){return JSON.stringify(desktopChoice?.devices.map(({id,name})=>({id,name}))||[]);}
export function bleBridgeSelectionPending(){return desktopChoice!==null;}
export function selectBleBridge(id){
    const choice=desktopChoice;if(!choice)return;
    const device=choice.devices.find(device=>device.id===id);
    if(device){desktopChoice=null;choice.resolve(device);}
    else if(!id){desktopChoice=null;choice.reject(new Error('BLE selection cancelled'));}
}
function localPage(){
    const page=globalThis.location;
    return (page?.protocol==='http:'||page?.protocol==='https:')&&
        ['localhost','127.0.0.1','[::1]'].includes(page.hostname);
}
async function desktopDevices(){
    if(!/Win/.test(navigator.userAgentData?.platform||navigator.platform||'')||typeof fetch==='undefined')return [];
    const found=await Promise.allSettled([17631,17632,17633,17634,17635].map(async port=>{
        const controller=new AbortController(),timer=setTimeout(()=>controller.abort(),250);
        try{
            const response=await fetch(`http://127.0.0.1:${port}/e-midi/ble/v1`,{signal:controller.signal,cache:'no-store',credentials:'omit',redirect:'error'});
            if(!response.ok)return [];
            const value=await response.json();if(value.protocol!=='e-midi-ble-bridge-v1'||!Array.isArray(value.devices))return [];
            return value.devices.slice(0,64).filter(device=>{
                if(typeof device.id!=='string'||typeof device.name!=='string'||typeof device.endpoint!=='string')return false;
                try{const url=new URL(device.endpoint);return url.protocol==='ws:'&&url.hostname==='127.0.0.1'&&/^\/ble\/[a-f0-9]{64}$/.test(url.pathname);}catch{return false;}
            });
        }finally{clearTimeout(timer);}
    }));
    return found.filter(result=>result.status==='fulfilled').flatMap(result=>result.value);
}
const connections=new Map();
async function serialized(device,operation,label){
    const controller=new AbortController();
    try{
        const run=()=>bounded(operation(),label);
        return await bounded(navigator.locks?.request
            ?navigator.locks.request('e-midi-ble:'+device.id,{signal:controller.signal},run):run(),label);
    }finally{controller.abort();}
}
async function bounded(operation,label,timeout=10000){
    let timer;
    try{return await Promise.race([operation,new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error(`BLE ${label} timed out. Retry BLE pairing.`)),timeout);})]);}
    finally{clearTimeout(timer);}
}
class BleSessionSocket {
    constructor(){
        this.readyState=0;this.onopen=this.onmessage=this.onerror=this.onclose=null;
        this.queue=[];this.clockQueue=[];this.pending=new Map();this.serial=0;
        this.text='';this.decoder=new TextDecoder('utf-8',{fatal:true});this.closed=false;
        this.channel=crypto.getRandomValues(new Uint32Array(1))[0]||1;
        // Start discovery during the button's user activation.
        try {
            if(!globalThis.isSecureContext)throw new Error('BLE clock needs HTTPS or localhost.');
            this.connect(this.choose());
        }catch(e){queueMicrotask(()=>this.fail(e));}
    }
    async choose(){
        // Keep remote pages on the user gesture and never probe their loopback ports.
        const devices=localPage()?await desktopDevices():[];if(this.closed)return null;
        if(devices.length)return new Promise((resolve,reject)=>{if(desktopChoice)desktopChoice.reject(new Error('BLE selection replaced'));desktopChoice={socket:this,devices,resolve,reject};});
        if(!navigator.bluetooth?.requestDevice)throw new Error(localPage()
            ?'This browser does not support Web Bluetooth. Open Chrome or Edge, or connect the desktop app over BLE first.'
            :'This browser does not support Web Bluetooth. Open Chrome or Edge to pair directly.');
        return navigator.bluetooth.requestDevice({filters:[{services:[BLE_SERVICE]}]});
    }
    async connect(choice){
        try {
            let device=await choice;if(this.closed)return;
            if(device.endpoint){await this.connectDesktop(device);return;}
            const cached=connections.get(device.id);
            if(cached?.device.gatt.connected)device=cached.device;
            this.device=device;this.disconnected=()=>this.fail(new Error('Bluetooth link lost. Reconnect to the host.'));
            device.addEventListener('gattserverdisconnected',this.disconnected);
            if(cached?.device.gatt.connected){
                this.rx=cached.rx;this.tx=cached.tx;this.link=cached;cached.clients++;
                this.receive=event=>this.notification(event.target.value);
                this.tx.addEventListener('characteristicvaluechanged',this.receive);
                await this.openChannel();return;
            }
            connections.delete(device.id);
            const server=await this.gatt(()=>device.gatt.connect(),'connection');if(this.closed){server.disconnect();return;}
            // Enumerate before selecting. UUID-filtered discovery can expose an
            // incomplete Windows cache after another application connects first.
            const services=await this.gatt(()=>server.getPrimaryServices(),'service discovery');
            const service=services.find(service=>service.uuid===BLE_SERVICE);
            if(!service)throw new Error('BLE music service is unavailable. Make sure the host uses the current build.');
            try {
                const characteristics=await this.gatt(()=>service.getCharacteristics(),'characteristic discovery');
                this.rx=characteristics.find(characteristic=>characteristic.uuid===BLE_RX);
                this.tx=characteristics.find(characteristic=>characteristic.uuid===BLE_TX);
                if(!this.rx||!this.tx)throw new Error('Music characteristics are missing');
            }catch(error){
                throw new Error('BLE music service is unavailable. Make sure both apps use the current build and Android is hosting, then retry BLE pairing.',{cause:error});
            }
            this.receive=event=>this.notification(event.target.value);
            this.tx.addEventListener('characteristicvaluechanged',this.receive);
            await this.gatt(()=>this.tx.startNotifications(),'notification subscription');
            if(this.closed){this.tx.removeEventListener('characteristicvaluechanged',this.receive);return;}
            this.link={device,rx:this.rx,tx:this.tx,clients:1};connections.set(device.id,this.link);
            await this.openChannel();
        }catch(e){this.fail(e);}
    }
    async connectDesktop(device){
        const socket=new WebSocket(device.endpoint),pending=new Map();let serial=0;
        const gatt={connected:false,disconnect(){socket.close();}};
        this.device={id:device.id,gatt};
        this.rx={writeValueWithResponse:bytes=>new Promise((resolve,reject)=>{
            const id=++serial;pending.set(id,{resolve,reject});
            try{socket.send(JSON.stringify({id,bytes:Array.from(bytes)}));}catch(error){pending.delete(id);reject(error);}
        })};
        await bounded(new Promise((resolve,reject)=>{
            socket.onopen=()=>{gatt.connected=true;resolve();};
            socket.onerror=()=>reject(new Error('Desktop BLE link is unavailable'));
            socket.onclose=()=>{gatt.connected=false;const error=new Error('Desktop BLE link closed');reject(error);for(const request of pending.values())request.reject(error);pending.clear();this.close();};
            socket.onmessage=event=>{try{
                const packet=JSON.parse(event.data);
                if(packet.ack!==undefined){const request=pending.get(packet.ack);pending.delete(packet.ack);if(request){if(packet.ok)request.resolve();else request.reject(new Error(packet.error||'BLE write failed'));}}
                else if(Array.isArray(packet.frame)){const bytes=Uint8Array.from(packet.frame);this.notification(new DataView(bytes.buffer));}
            }catch(error){this.fail(error);}};
        }),'desktop BLE connection');
        await this.openChannel();
    }
    async hello(){
        const bytes=new Uint8Array(5);
        bytes[0]=7;
        new DataView(bytes.buffer).setUint32(1,this.channel,true);
        await this.gatt(()=>this.rx.writeValueWithResponse(bytes),'session handshake');
    }
    async openChannel(){
            await this.hello();
            if(this.closed){this.close();return;}
            this.lastProbe=this.lastClock=networkNow();this.readyState=1;this.onopen?.(new Event('open'));
            // Rendering may stop in a background tab. The transport owns liveness.
            this.clockTimer=setInterval(()=>this.checkClock(),500);
    }
    checkClock(){
        if(this.closed)return;
        if(this.identity)this.probe();
        else if(networkNow()-this.lastClock>10000)this.fail(new Error('No host announcement. Check that BLE hosting is on and reconnect.'));
    }
    async gatt(operation,label){
        const run=async()=>{
            for(let attempt=0;;attempt++){
                if(this.closed)throw new Error('BLE clock is disconnected');
                try{return await operation();}
                catch(error){
                    if(attempt>=100||!/GATT operation already in progress/i.test(error.message))throw error;
                    await new Promise(resolve=>setTimeout(resolve,25+Math.random()*25));
                }
            }
        };
        // Chrome shares a device's GATT operation slot between tabs. Web Locks
        // coordinate our tabs; retries also cover another application's access.
        return serialized(this.device,run,label);
    }
    message(packet){this.onmessage?.(new MessageEvent('message',{data:typeof packet==='string'?packet:JSON.stringify(packet)}));}
    notification(value){
        if(this.closed)return;
        try {
            const bytes=new Uint8Array(value.buffer,value.byteOffset,value.byteLength);
            if(bytes.length<5)throw new Error('Invalid BLE channel frame');
            if(value.getUint32(1,true)!==this.channel)return;
            if(bytes[0]===6){
                if(bytes.length!==19)throw new Error('Invalid BLE clock response');
                const seq=value.getUint16(5,true),t0=this.pending.get(seq);this.pending.delete(seq);
                if(t0===undefined||!this.identity||networkNow()-t0>2000)return;
                const t1=value.getFloat64(7,true),t2=t1+value.getUint32(15,true)/1000;
                if(!Number.isFinite(t1)||!Number.isFinite(t2)||t2<t1)throw new Error('Invalid BLE clock timestamp');
                this.lastClock=networkNow();
                this.message({type:'pong',...this.identity,t0,t1,t2});return;
            }
            if(bytes[0]!==4)throw new Error('Unknown BLE frame');
            this.text+=this.decoder.decode(bytes.subarray(5),{stream:true});
            if(this.text.length>8192)throw new Error('BLE session packet is too large');
            let end;
            while((end=this.text.indexOf('\n'))>=0){
                const line=this.text.slice(0,end);this.text=this.text.slice(end+1);
                if(!line)continue;
                const packet=JSON.parse(line);
                // The initial full ping binds the follower identity. All clock
                // estimates use the compact response, never fragmented JSON.
                if(packet.type!=='pong')this.message(line);
            }
        }catch(e){this.fail(e);}
    }
    send(text){
        if(this.readyState!==1)throw new Error('BLE clock is disconnected');
        const packet=JSON.parse(text);
        if(packet.type==='ping'){
            if(!this.identity){
                this.identity={node:packet.node,host:packet.host};
                this.queue.push(new TextEncoder().encode(text+'\n'));
            }
            // A synchronous failure would re-enter the WASM caller while it
            // holds the session borrow. Report errors after send returns.
            queueMicrotask(()=>this.probe());
        }else{
            const bytes=new TextEncoder().encode(text+'\n');
            if(bytes.length>4097)throw new Error('BLE packet is too large');
            this.queue.push(bytes);
        }
        if(this.queue.length>32||this.clockQueue.length>4){queueMicrotask(()=>this.fail(new Error('BLE clock link is congested')));return;}
        this.pump();
    }
    probe(){
        if(this.closed)return;
        if(this.clockQueue.length===0)this.clockQueue.push(true);
        this.pump();
    }
    async writePacket(packet){
        for(let offset=0;offset<packet.length;offset+=15){
            if(this.closed)return;
            const chunk=packet.subarray(offset,offset+15),frame=new Uint8Array(chunk.length+5);
            frame[0]=4;
            new DataView(frame.buffer).setUint32(1,this.channel,true);
            frame.set(chunk,5);
            await this.gatt(()=>this.rx.writeValueWithResponse(frame),'session write');
        }
    }
    async pump(){
        if(this.writing||this.closed)return;this.writing=true;
        try {
            while(!this.closed&&(this.queue.length||this.clockQueue.length)){
                // Chrome may suspend the tab longer than the host retains idle
                // channels. A hello is idempotent; keep this subscription and ID.
                if(this.bound&&this.identity&&(this.rebind||networkNow()-this.lastProbe>5000)){
                    this.pending.clear();
                    try{
                        await this.hello();
                        if(this.closed)return;
                        const ping={type:'ping',...this.identity,t0:networkNow()};
                        await this.writePacket(new TextEncoder().encode(JSON.stringify(ping)+'\n'));
                        this.rebind=false;
                        this.lastProbe=networkNow();
                    }catch(error){
                        if(!this.device?.gatt?.connected)throw error;
                        this.rebind=true;
                        return; // The next clock tick retries, without a busy loop.
                    }
                }
                if(this.clockQueue.length&&this.bound){
                    this.clockQueue.shift();const seq=(++this.serial)&65535;
                    const bytes=new Uint8Array(7),view=new DataView(bytes.buffer);bytes[0]=5;view.setUint32(1,this.channel,true);view.setUint16(5,seq,true);
                    for(const [id,t] of this.pending)if(networkNow()-t>2000)this.pending.delete(id);
                    try{
                        await this.gatt(()=>{
                            this.lastProbe=networkNow();
                            this.pending.set(seq,this.lastProbe);
                            return this.rx.writeValueWithResponse(bytes);
                        },'clock write');
                    }catch(error){
                        this.pending.delete(seq);
                        if(!this.device?.gatt?.connected)throw error;
                        this.rebind=true;
                        return;
                    }
                    continue;
                }
                const packet=this.queue.shift();if(!packet)break;
                try{
                    await this.writePacket(packet);
                    this.bound=true;
                }catch(error){
                    // An in-flight status write can resume after the host evicted
                    // the channel. Never replay a partially sent action.
                    if(!this.bound||!this.device?.gatt?.connected||networkNow()-this.lastProbe<=5000)throw error;
                    this.rebind=true;
                    return;
                }
            }
        }catch(e){this.fail(e);}finally{this.writing=false;}
    }
    fail(error){
        if(this.closed)return;
        try{this.onerror?.(new ErrorEvent('error',{message:error.message||String(error)}));}finally{this.close(true);}
    }
    close(failed=false){
        if(this.closed)return;this.closed=true;this.readyState=3;
        if(desktopChoice?.socket===this){const choice=desktopChoice;desktopChoice=null;choice.reject(new Error('BLE selection closed'));}
        clearInterval(this.clockTimer);
        this.queue.length=this.clockQueue.length=0;this.pending.clear();
        if(this.tx&&this.receive)this.tx.removeEventListener('characteristicvaluechanged',this.receive);
        if(this.disconnected)this.device.removeEventListener('gattserverdisconnected',this.disconnected);
        // Keep healthy desktop channels shared, but never reuse a failed idle link.
        const link=this.link;
        if(link)link.clients--;
        const mobile=/Android/i.test(navigator.userAgentData?.platform||navigator.userAgent||'');
        if(link&&this.device.gatt.connected&&!(link.clients===0&&(mobile||failed))){
            const bye=new Uint8Array(5);bye[0]=8;new DataView(bye.buffer).setUint32(1,this.channel,true);
            void serialized(this.device,()=>this.rx.writeValueWithResponse(bye),'channel close').catch(()=>{
                if(!link.clients&&connections.get(this.device.id)===link){
                    connections.delete(this.device.id);
                    this.device.gatt.disconnect();
                }
            });
        }else{
            if(this.device&&(!connections.has(this.device.id)||connections.get(this.device.id)===link)){
                connections.delete(this.device.id);
                this.device.gatt.disconnect();
            }
        }
        this.onclose?.(new Event('close'));
    }
}
