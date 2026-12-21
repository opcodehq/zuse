const UUID = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
const HOST = new RegExp(`^p-(${UUID})\\.`, 'i');
const keys = new Map();
const permissions = new Map();
const encoder = new TextEncoder();
function failure(status) { return new Response(status === 404 ? 'Not found' : status === 403 ? 'Access denied' : 'Publication unavailable', {status,headers:{'cache-control':'no-store','content-type':'text/plain; charset=utf-8','x-content-type-options':'nosniff'}}); }
function origin(value, access = false) {
  const url = new URL(value);
  if (url.username || url.password || url.pathname !== '/' || url.search || url.hash || (url.protocol !== 'https:' && !(url.protocol === 'http:' && ['127.0.0.1','localhost'].includes(url.hostname)))) throw Error('Invalid origin');
  if (access && (url.protocol !== 'https:' || !/^[a-z0-9-]+\.cloudflareaccess\.com$/.test(url.hostname))) throw Error('Invalid identity issuer');
  return url.origin;
}
function decode(value) {
  if (!/^[a-zA-Z0-9_-]+$/.test(value)) throw Error('Invalid token encoding');
  const bytes = Uint8Array.from(atob(value.replace(/-/g,'+').replace(/_/g,'/')), c=>c.charCodeAt(0));
  return bytes;
}
// Logged with the failure's own message only: never a token, header or body.
function logFailure(stage, error) { console.error(`publication ${stage} failed: ${error?.message ?? error}`); }
class ControlError extends Error { constructor(status) { super(`Control request failed (http ${status})`); this.status = status; } }
async function boundedJson(response, max = 524288) {
  if (!response.ok) throw new ControlError(response.status);
  const reader = response.body?.getReader();
  if (!reader) throw Error('Missing body');
  let size = 0; const chunks=[];
  try { while (true) { const {value,done}=await reader.read(); if(done) break; size+=value.length; if(size>max) throw Error('Response too large'); chunks.push(value); } }
  finally { reader.releaseLock(); }
  const body=new Uint8Array(size); let offset=0; for(const chunk of chunks) {body.set(chunk,offset);offset+=chunk.length;}
  return JSON.parse(new TextDecoder().decode(body));
}
async function signingKey(issuer,kid,fetcher,now) {
  let cache=keys.get(issuer);
  if (!cache || cache.until<=now || (!cache.keys.some(key=>key.kid===kid) && cache.refreshed+30000<=now)) {
    const response=await fetcher(`${issuer}/cdn-cgi/access/certs`,{redirect:'error',signal:AbortSignal.timeout(10000)});
    const data=await boundedJson(response);
    if(!Array.isArray(data.keys) || data.keys.length>16) throw Error('Invalid signing keys');
    cache={keys:data.keys,until:now+300000,refreshed:now}; keys.set(issuer,cache);
    if(keys.size>16) keys.delete(keys.keys().next().value);
  }
  const jwk=cache.keys.find(key=>key.kid===kid && key.kty==='RSA' && (!key.alg || key.alg==='RS256') && (!key.use || key.use==='sig'));
  if(!jwk) throw Error('Unknown signing key');
  return crypto.subtle.importKey('jwk',jwk,{name:'RSASSA-PKCS1-v1_5',hash:'SHA-256'},false,['verify']);
}
export async function verifyAccess(token,issuer,audience,fetcher=fetch,now=Date.now()) {
  if(!token || token.length>16384 || !audience || audience.length>256) throw Error('Missing access token');
  issuer=origin(issuer,true);
  const parts=token.split('.'); if(parts.length!==3) throw Error('Invalid token');
  const header=JSON.parse(new TextDecoder().decode(decode(parts[0])));
  const claims=JSON.parse(new TextDecoder().decode(decode(parts[1])));
  const sec=Math.floor(now/1000);
  if(header.alg!=='RS256' || typeof header.kid!=='string' || header.kid.length>256 || claims.iss!==issuer || claims.type!=='app' || !Number.isSafeInteger(claims.exp) || claims.exp<=sec || (claims.nbf!==undefined && (!Number.isSafeInteger(claims.nbf) || claims.nbf>sec)) || !Array.isArray(claims.aud) || !claims.aud.includes(audience)) throw Error('Invalid access claims');
  const key=await signingKey(issuer,header.kid,fetcher,now);
  if(!await crypto.subtle.verify('RSASSA-PKCS1-v1_5',key,decode(parts[2]),encoder.encode(`${parts[0]}.${parts[1]}`))) throw Error('Invalid signature');
  const actor=claims.custom?.sub;
  if(typeof actor!=='string' || !/^[A-Za-z0-9_-]{1,128}$/.test(actor)) throw Error('Missing account identity');
  return actor;
}
function requestPath(url) {
  const path=decodeURIComponent(url.pathname).replace(/^\//,'');
  if(path.length>2048 || /[\\\x00-\x1f\x7f]/.test(path) || path.replace(/\/$/,'').split('/').some(p=>p==='.' || p==='..' || p==='')) {
    if(path==='') return '/index.html';
    throw Error('Invalid path');
  }
  return path.endsWith('/') ? `/${path}index.html` : `/${path}`;
}
export function byteRange(value,size) {
  if(!value) return null;
  const match=/^bytes=(\d*)-(\d*)$/.exec(value);
  if(!match || (!match[1]&&!match[2]) || !Number.isSafeInteger(size) || size<=0) throw Error('Invalid range');
  let start, end;
  if(!match[1]) {const suffix=Number(match[2]);if(!Number.isSafeInteger(suffix)||suffix<=0)throw Error('Invalid suffix');start=Math.max(0,size-suffix);end=size-1;}
  else {start=Number(match[1]);end=match[2]?Math.min(Number(match[2]),size-1):size-1;}
  if(!Number.isSafeInteger(start)||!Number.isSafeInteger(end)||start<0||start>=size||end<start)throw Error('Invalid range');
  return {offset:start,length:end-start+1};
}
export async function serve(request,env,fetcher=fetch,now=Date.now()) {
  if(!['GET','HEAD'].includes(request.method)) return new Response(null,{status:405,headers:{allow:'GET, HEAD','cache-control':'no-store'}});
  let url,path,id,control;
  try {url=new URL(request.url);id=HOST.exec(url.hostname)?.[1]?.toLowerCase();if(!id)return failure(404);path=requestPath(url);}
  catch{return failure(404);}
  try {control=origin(env.CONTROL_ORIGIN);if(!env.CONTROL_TOKEN || !env.PUBLICATIONS)throw Error('Missing CONTROL_TOKEN or PUBLICATIONS binding');}
  catch(error){logFailure('configuration',error);return failure(503);}
  const call=async (action,body)=>boundedJson(await fetcher(`${control}/v1/cloud/publications/${action}`,{method:'POST',headers:{authorization:`Bearer ${env.CONTROL_TOKEN}`,'content-type':'application/json'},body:JSON.stringify(body),redirect:'error',signal:AbortSignal.timeout(15000)}));
  let metadata;
  try {metadata=await call('resolve',{hostname:url.hostname,path,spa:request.headers.get('accept')?.includes('text/html')??false});}
  catch(error) {
    // Only the control plane saying "no such publication or file" is a 404;
    // a failed call is an outage and must not read as a missing page.
    if(error instanceof ControlError && error.status===404)return failure(404);
    logFailure('resolve',error);return failure(503);
  }
  const prefix=`publications/${id}/versions/${metadata.versionId}/`;
  if(metadata.publicationId!==id || !new RegExp(`^${UUID}$`,'i').test(metadata.versionId) || !Number.isSafeInteger(metadata.revision) || metadata.revision<1 || !['private','public'].includes(metadata.visibility))return failure(503);
  let listingBody;
  if(Array.isArray(metadata.listing)) {
    if(metadata.listing.length<1 || metadata.listing.length>128 || metadata.listing.some(file=>typeof file.path!=='string' || file.path.length>2048 || /[\\\x00-\x1f\x7f]/.test(file.path) || file.path.split('/').some(part=>!part || part==='.' || part==='..') || !Number.isSafeInteger(file.size) || file.size<0))return failure(503);
    const escape=value=>String(value).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
    // A version without index.html gets a generated index: images as a
    // gallery, every other file as a link. Same-origin, so the same access.
    const href=file=>`/${file.path.split('/').map(encodeURIComponent).join('/')}`;
    const image=file=>typeof file.contentType==='string' ? /^image\/(?:png|jpeg|gif|webp|avif|svg\+xml)$/.test(file.contentType) : /\.(?:png|jpe?g|gif|webp|avif|svg)$/i.test(file.path);
    const images=metadata.listing.filter(image), others=metadata.listing.filter(file=>!image(file));
    const gallery=images.map(file=>`<figure><a href="${href(file)}"><img src="${href(file)}" alt="${escape(file.path)}" loading="lazy"></a><figcaption>${escape(file.path)}</figcaption></figure>`).join('');
    const rows=others.map(file=>`<li><a href="${href(file)}">${escape(file.path)}</a> <small>${file.size.toLocaleString('en-US')} bytes</small></li>`).join('');
    listingBody=encoder.encode(`<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${escape(metadata.name??'Published files')}</title><style>body{max-width:960px;margin:60px auto;padding:0 24px;font:16px/1.6 system-ui;color:#21352e;background:#f8faf8}h1{font-size:28px}li{padding:12px 0;border-bottom:1px solid #dce5df;list-style:none}ul{padding:0}a{color:#176950}small{float:right;color:#66776f}.gallery{display:grid;grid-template-columns:repeat(auto-fill,minmax(260px,1fr));gap:20px}figure{margin:0}img{width:100%;height:auto;border:1px solid #dce5df;border-radius:6px;background:#fff}figcaption{font-size:14px;color:#66776f;word-break:break-all}</style><h1>${escape(metadata.name??'Published files')}</h1>${gallery?`<div class="gallery">${gallery}</div>`:''}${rows?`<ul>${rows}</ul>`:''}</html>`);
    metadata.contentType='text/html; charset=utf-8';metadata.size=listingBody.length;
    metadata.sha256=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',listingBody)),b=>b.toString(16).padStart(2,'0')).join('');
  } else if(typeof metadata.storageKey!=='string' || !metadata.storageKey.startsWith(prefix) || metadata.storageKey.includes('..') || !Number.isSafeInteger(metadata.size) || metadata.size<0 || typeof metadata.contentType!=='string' || /[\r\n]/.test(metadata.contentType) || !/^[a-f0-9]{64}$/.test(metadata.sha256))return failure(503);
  if(metadata.visibility==='private') {
    try {
      if(env.ACCESS_TEAM_DOMAIN && origin(metadata.accessTeamDomain,true)!==origin(env.ACCESS_TEAM_DOMAIN,true)) throw Error('Wrong issuer');
      const actor=await verifyAccess(request.headers.get('cf-access-jwt-assertion'),metadata.accessTeamDomain,metadata.accessAudience,fetcher,now);
      const permissionKey=`${id}:${metadata.revision}:${actor}`;
      if((permissions.get(permissionKey)??0)<=now) {
        const allowed=await call('authorize',{publicationId:id,actorId:actor});
        if(allowed.authorized!==true || allowed.revision!==metadata.revision)throw Error('Access denied');
        permissions.set(permissionKey,now+10000);
        if(permissions.size>10000)permissions.delete(permissions.keys().next().value);
      }
    } catch(error) {logFailure('access',error);return failure(403);}
  }
  const etag=`"${metadata.sha256}"`;
  const headers=new Headers({'content-type':metadata.contentType,'cache-control':'no-store','x-content-type-options':'nosniff','referrer-policy':'no-referrer','accept-ranges':'bytes',etag});
  if(request.headers.get('if-none-match')?.split(',').some(v=>v.trim()===etag || v.trim()==='*')) return new Response(null,{status:304,headers});
  let range;
  try {range=byteRange(request.headers.get('range'),metadata.size);}catch{headers.set('content-range',`bytes */${metadata.size}`);return new Response(null,{status:416,headers});}
  headers.set('content-length',String(range?.length??metadata.size));
  if(range)headers.set('content-range',`bytes ${range.offset}-${range.offset+range.length-1}/${metadata.size}`);
  if(!/^(?:text\/|image\/|application\/(?:javascript|json|pdf|wasm))/.test(metadata.contentType))headers.set('content-disposition',`attachment; filename="${(typeof metadata.path==='string'?metadata.path:path).split('/').pop().replace(/[^a-zA-Z0-9._-]/g,'_')}"`);
  if(listingBody)headers.set('content-security-policy',"default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'");
  if(request.method==='HEAD')return new Response(null,{status:range?206:200,headers});
  if(listingBody)return new Response(range?listingBody.subarray(range.offset,range.offset+range.length):listingBody,{status:range?206:200,headers});
  try {
    const object=await env.PUBLICATIONS.get(metadata.storageKey,range?{range}:undefined);
    if(!object || object.size!==metadata.size)throw Error(object?'Stored object size mismatch':'Stored object missing');
    return new Response(object.body,{status:range?206:200,headers});
  } catch(error){logFailure('storage',error);return failure(503);}
}
export default {fetch(request,env) {return serve(request,env);}};
