import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createZuseClient, ZuseError } from '../dist/index.js';

class FakeSocket extends EventTarget {
  static last: FakeSocket;
  sent: any[] = [];
  constructor(_url: string) { super(); FakeSocket.last = this; queueMicrotask(() => this.dispatchEvent(new Event('open'))); }
  send(text: string) { this.sent.push(JSON.parse(text)); }
  close() { this.dispatchEvent(new Event('close')); }
  receive(value: object) { this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(value) })); }
}
function client() { return createZuseClient({ endpoint:'ws://127.0.0.1:27654', token:'private', webSocket:FakeSocket as unknown as typeof WebSocket }); }
async function sent() { await new Promise(resolve => setImmediate(resolve)); return FakeSocket.last; }

test('authenticates envelopes and preserves a nullable result', async () => {
  const api=client(); const result=api.call('InternCommand',{commandId:'same-id'}); const socket=await sent();
  const request=socket.sent[0]; assert.equal(request.method,'ControlCall'); assert.equal(request.params.token,'private');
  assert.equal(request.params.params.commandId,'same-id'); socket.receive({id:request.id,ok:null}); assert.equal(await result,null);api.close();
});
test('cancellation sends cancellation without replay', async () => {
  const api=client();const controller=new AbortController();const result=api.call('ControlInfo',{}, {signal:controller.signal});
  const rejected=assert.rejects(result,(e:any)=>e.code==='cancelled'); const socket=await sent();controller.abort();await rejected;
  assert.deepEqual(socket.sent[1],{id:socket.sent[0].id,cancel:true});api.close();
});
test('transport failure rejects writes and never replays them', async () => {
  const api=client();const result=api.call('InternCommand',{});const rejected=assert.rejects(result,(e:any)=>e.code==='transport');const socket=await sent();
  socket.close();await rejected;assert.equal(socket.sent.length,1);
});
test('remote connections require TLS and credentials stay out of URLs',()=>{
  assert.throws(()=>createZuseClient({endpoint:'ws://remote.example/api/control',token:'secret'}));
  assert.throws(()=>createZuseClient({endpoint:'wss://remote.example/api/control?token=secret',token:'secret'}));
});
test('malformed response frames fail pending operations as transport errors', async () => {
  for (const frame of [null, [], { id: 1, err: 42 }, { id: 1 }]) {
    const api = client();
    const result = api.info();
    const rejected = assert.rejects(result, (e: any) => e.code === 'transport');
    const socket = await sent();
    socket.receive(frame as any);
    await rejected;
    api.close();
  }
});
test('Intern operations go out under their pre-rename names', async () => {
  const api=client(); void api.interns.files('z', true).catch(()=>{}); const socket=await sent();
  const request=socket.sent[0]; assert.equal(request.params.method,'ZapperFiles');
  assert.deepEqual(request.params.params,{history:true,zapperId:'z'});
  assert.equal(api.zappers, api.interns); api.close();
});
test('events read either id field', async () => {
  const api=client(); const result=api.interns.events('z'); const socket=await sent();
  socket.receive({id:socket.sent[0].id,ok:[{id:'e',zapperId:'z',workerChatId:'',kind:'settled',summary:'',acknowledged:false}]});
  assert.equal((await result)[0]!.internId,'z'); api.close();
});
