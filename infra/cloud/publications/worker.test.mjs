import {test} from 'node:test';
import assert from 'node:assert/strict';
import worker,{serve,verifyAccess,byteRange} from './worker.mjs';
let revisions=0;
const id='11111111-1111-4111-8111-111111111111', version='22222222-2222-4222-8222-222222222222';
const issuer='https://test-publications.cloudflareaccess.com',aud='audience';
const pair=await crypto.subtle.generateKey({name:'RSASSA-PKCS1-v1_5',modulusLength:2048,publicExponent:new Uint8Array([1,0,1]),hash:'SHA-256'},true,['sign','verify']);
const jwk={...await crypto.subtle.exportKey('jwk',pair.publicKey),kid:'publication-key',alg:'RS256',use:'sig'};
const encode=v=>Buffer.from(typeof v==='string'?v:JSON.stringify(v)).toString('base64url');
async function token(changes={}) {const now=Math.floor(Date.now()/1000);const body=`${encode({alg:'RS256',kid:jwk.kid})}.${encode({iss:issuer,aud:[aud],exp:now+300,nbf:now-1,type:'app',custom:{sub:'user-owner'},...changes})}`;const signature=await crypto.subtle.sign('RSASSA-PKCS1-v1_5',pair.privateKey,new TextEncoder().encode(body));return `${body}.${Buffer.from(signature).toString('base64url')}`;}
function fixture({visibility='private',authorized=true,active=true}={}) {
 const calls=[],reads=[],revision=++revisions;
 const env={CONTROL_ORIGIN:'https://control.example',CONTROL_TOKEN:'edge-secret',ACCESS_TEAM_DOMAIN:issuer,PUBLICATIONS:{async get(key,options){reads.push({key,options});const bytes=Buffer.from('hello');return {size:5,body:options?.range?bytes.subarray(options.range.offset,options.range.offset+options.range.length):bytes};}}};
 const fetcher=async (url,options)=>{
   calls.push({url,options});
   if(url===`${issuer}/cdn-cgi/access/certs`)return Response.json({keys:[jwk]});
   assert.equal(options.headers.authorization,'Bearer edge-secret');assert.equal(options.redirect,'error');
   if(url.endsWith('/resolve')){assert.ok(JSON.parse(options.body).path.startsWith('/'));}
   if(url.endsWith('/resolve'))return active?Response.json({publicationId:id,versionId:version,visibility,revision,storageKey:`publications/${id}/versions/${version}/0`,contentType:'text/html; charset=utf-8',size:5,sha256:'a'.repeat(64),accessAudience:aud,accessTeamDomain:issuer}):new Response(null,{status:404});
   if(url.endsWith('/authorize')){assert.deepEqual(JSON.parse(options.body),{publicationId:id,actorId:'user-owner'});return authorized?Response.json({authorized:true,revision}):new Response(null,{status:403});}
   throw Error('Unexpected request');
 };
 return {env,fetcher,calls,reads};
}
const request=(path='/',options={})=>new Request(`https://p-${id}.example.net${path}`,options);
test('private content requires signed app audience and current account permission',async()=>{
 const f=fixture();
 assert.equal((await serve(request(),f.env,f.fetcher)).status,403);assert.equal(f.reads.length,0);
 const jwt=await token();const ok=await serve(request('/',{headers:{'cf-access-jwt-assertion':jwt}}),f.env,f.fetcher);
 assert.equal(ok.status,200);assert.equal(await ok.text(),'hello');assert.equal(ok.headers.get('cache-control'),'no-store');assert.equal(ok.headers.get('x-content-type-options'),'nosniff');
 const denied=fixture({authorized:false});assert.equal((await serve(request('/',{headers:{'cf-access-jwt-assertion':jwt}}),denied.env,denied.fetcher)).status,403);assert.equal(denied.reads.length,0);
});
test('forged expired wrong audience and service tokens cannot reach storage',async()=>{
 const f=fixture();
 for(const jwt of [await token({aud:['other-app']}),await token({exp:1}),await token({custom:{}}),await token({nbf:Math.floor(Date.now()/1000)+3600}),`${await token()}x`]) {
  assert.equal((await serve(request('/',{headers:{'cf-access-jwt-assertion':jwt}}),f.env,f.fetcher)).status,403);
 }
 assert.equal(f.reads.length,0);
});
test('public outputs support ranges HEAD and conditional reads but unpublish wins before cache checks',async()=>{
 const f=fixture({visibility:'public'});
 const ranged=await serve(request('/',{headers:{range:'bytes=1-3'}}),f.env,f.fetcher);assert.equal(ranged.status,206);assert.equal(await ranged.text(),'ell');assert.equal(ranged.headers.get('content-range'),'bytes 1-3/5');
 const head=await serve(request('/',{method:'HEAD'}),f.env,f.fetcher);assert.equal(head.status,200);assert.equal(await head.text(),'');assert.equal(f.reads.length,1);
 const conditional=await serve(request('/',{headers:{'if-none-match':`"${'a'.repeat(64)}"`}}),f.env,f.fetcher);assert.equal(conditional.status,304);
 const revoked=fixture({visibility:'public',active:false});assert.equal((await serve(request('/',{headers:{'if-none-match':'*'}}),revoked.env,revoked.fetcher)).status,404);assert.equal(revoked.reads.length,0);
 assert.equal((await serve(request('/',{headers:{range:'bytes=10-20'}}),f.env,f.fetcher)).status,416);
});
test('no alternate host or encoded path can escape the published manifest',async()=>{
 const f=fixture({visibility:'public'});
 for(const req of [new Request('https://other.example.net/'),request('/%252e%252e/private'),request('/a%2fb%2f..%2fc'),request('/a%5cb'),request('//private')]) {
  const result=await serve(req,f.env,async(url,options)=>{if(url.endsWith('/resolve')){const body=JSON.parse(options.body);assert.ok(!body.path.includes('..'));return new Response(null,{status:404});}return f.fetcher(url,options);});
  assert.equal(result.status,404);
 }
 assert.equal(f.reads.length,0);
});
test('range parser handles suffixes and rejects multiple unsafe or oversized bounds',()=>{
 assert.deepEqual(byteRange('bytes=-2',5),{offset:3,length:2});assert.deepEqual(byteRange('bytes=2-',5),{offset:2,length:3});
 for(const value of ['bytes=1-2,3-4','bytes=-0','bytes=5-','bytes=3-2','bytes=99999999999999999999-'])assert.throws(()=>byteRange(value,5));
});

test('the Worker entrypoint accepts the platform execution context',async()=>{
 const f=fixture({visibility:'public'}),previous=globalThis.fetch;
 globalThis.fetch=f.fetcher;
 try {const response=await worker.fetch(request(),f.env,{waitUntil(){}});assert.equal(response.status,200);assert.equal(await response.text(),'hello');}
 finally {globalThis.fetch=previous;}
});
test('current publication revision invalidates cached access and stale authorization cannot serve a version',async()=>{
 const f=fixture(),jwt=await token();
 const req=()=>request('/',{headers:{'cf-access-jwt-assertion':jwt}});
 const now=Date.now();
 assert.equal((await serve(req(),f.env,f.fetcher,now)).status,200);
 assert.equal((await serve(req(),f.env,f.fetcher,now+1000)).status,200);
 assert.equal(f.calls.filter(c=>c.url.endsWith('/authorize')).length,1);
 const denied=async(url,options)=>url.endsWith('/authorize')?new Response(null,{status:403}):f.fetcher(url,options);
 assert.equal((await serve(req(),f.env,denied,now+11000)).status,403);
 const changed=fixture();
 const stale=async(url,options)=>url.endsWith('/authorize')?Response.json({authorized:true,revision:0}):changed.fetcher(url,options);
 assert.equal((await serve(req(),changed.env,stale)).status,403);assert.equal(changed.reads.length,0);
});

test('a published file directory renders safe links with the same private authorization',async()=>{
 const f=fixture({visibility:'public'});
 const fetcher=async(url,options)=>{
  if(url.endsWith('/resolve'))return Response.json({publicationId:id,versionId:version,revision:++revisions,visibility:'public',name:'Files <script>',listing:[{path:'report.pdf',size:123},{path:'<script>.txt',size:42}]});
  return f.fetcher(url,options);
 };
 const response=await serve(request(),f.env,fetcher);assert.equal(response.status,200);
 const body=await response.text();assert.ok(body.includes('Files &lt;script&gt;'));assert.ok(body.includes('/%3Cscript%3E.txt'));assert.ok(!body.includes('<script>'));assert.equal(f.reads.length,0);
 assert.ok(response.headers.get('content-security-policy').includes("default-src 'none'"));
 const privateFetcher=async(url,options)=>url.endsWith('/resolve')?Response.json({publicationId:id,versionId:version,revision:++revisions,visibility:'private',accessAudience:aud,accessTeamDomain:issuer,listing:[{path:'secret.pdf',size:12}]}):f.fetcher(url,options);
 const denied=await serve(request(),f.env,privateFetcher);assert.equal(denied.status,403);assert.ok(!(await denied.text()).includes('secret.pdf'));
});

test('a single downloadable file retains its filename at the root link',async()=>{
 const f=fixture({visibility:'public'});
 const fetcher=async(url,options)=>{
  const response=await f.fetcher(url,options);
  if(!url.endsWith('/resolve'))return response;
  const metadata=await response.json();
  return Response.json({...metadata,contentType:'application/zip',path:'release.zip'});
 };
 const response=await serve(request(),f.env,fetcher);
 assert.equal(response.status,200);
 assert.equal(response.headers.get('content-disposition'),'attachment; filename="release.zip"');
 assert.equal(await response.text(),'hello');
});

// 2026-12-21: every production publication answered "Not found". The Worker
// fetches with redirect:'error', which throws on Cloudflare unless the
// fetch_redirect_error compatibility flag is on, and the catch turned the
// throw into a 404.
test('the deployed config enables the compatibility flag the fetches need',async()=>{
 const {readFile}=await import('node:fs/promises');
 const source=await readFile(new URL('./worker.mjs',import.meta.url),'utf8');
 const text=await readFile(new URL('./wrangler.jsonc',import.meta.url),'utf8');
 const config=JSON.parse(text.replace(/^\s*\/\/.*$/gm,''));
 if(/redirect:\s*['"]error['"]/.test(source)) {
  assert.ok(config.compatibility_flags?.includes('fetch_redirect_error'),'wrangler.jsonc must enable fetch_redirect_error');
  for(const [name,env] of Object.entries(config.env??{})) {
   if(env.compatibility_flags)assert.ok(env.compatibility_flags.includes('fetch_redirect_error'),`env ${name} overrides compatibility_flags without fetch_redirect_error`);
  }
 }
});

test('a failed control call is an outage that is logged, never a silent Not found',async()=>{
 const f=fixture({visibility:'public'}),logged=[],previous=console.error;
 console.error=(...args)=>logged.push(args.join(' '));
 try {
  const throwing=async(url,options)=>{if(url.endsWith('/resolve'))throw TypeError('Invalid redirect value, must be one of "follow" or "manual"');return f.fetcher(url,options);};
  const broken=await serve(request(),f.env,throwing);
  assert.equal(broken.status,503);assert.equal(await broken.text(),'Publication unavailable');
  assert.ok(logged.some(line=>line.includes('resolve failed') && line.includes('Invalid redirect value')));
  assert.ok(!logged.some(line=>line.includes('edge-secret')));
  const failing=async(url,options)=>url.endsWith('/resolve')?new Response(null,{status:503}):f.fetcher(url,options);
  assert.equal((await serve(request(),f.env,failing)).status,503);
  const missing=fixture({active:false});
  assert.equal((await serve(request(),missing.env,missing.fetcher)).status,404);
  const denied=fixture();logged.length=0;
  assert.equal((await serve(request(),denied.env,denied.fetcher)).status,403);
  assert.ok(logged.some(line=>line.includes('access failed')));
 } finally {console.error=previous;}
});

test('a version without index.html shows its images as a gallery and other files as links',async()=>{
 const f=fixture({visibility:'public'});
 const listing=[{path:'sheet-new.jpg',size:240999,contentType:'image/jpeg'},{path:'summary <x>.png',size:9,contentType:'image/png'},{path:'notes.txt',size:3,contentType:'text/plain'}];
 const fetcher=async(url,options)=>url.endsWith('/resolve')?Response.json({publicationId:id,versionId:version,revision:++revisions,visibility:'public',name:'Sheets',listing}):f.fetcher(url,options);
 const response=await serve(request('/',{headers:{accept:'text/html'}}),f.env,fetcher);
 assert.equal(response.status,200);
 const body=await response.text();
 assert.ok(body.includes('<img src="/sheet-new.jpg"'));
 assert.ok(body.includes('<img src="/summary%20%3Cx%3E.png" alt="summary &lt;x&gt;.png"'));
 assert.ok(body.includes('<a href="/notes.txt">notes.txt</a>'));
 assert.ok(!body.includes('<img src="/notes.txt"'));
 assert.ok(response.headers.get('content-security-policy').includes("img-src 'self'"));
 assert.equal(f.reads.length,0);
});
