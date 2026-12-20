// The Intern mascot on result pages. The server draws its still pose; this
// adds the motion: blinks, a greeting, an optional change of mood and a head
// that follows the pointer. The math is a trimmed port of
// apps/web-solid/src/features/interns/mascot-motion.ts, itself a port of
// crates/protocol/src/presentation/intern_mascots.rs; keep all three in step.
(()=>{
const svg=document.querySelector("svg.mascot");
if(!svg)return;
const M=JSON.parse(svg.dataset.mascot);
const paths=[...svg.querySelectorAll("path")];
const still=paths.map(p=>p.getAttribute("d"));
const grid=svg.viewBox.baseVal.width;
const reduce=matchMedia("(prefers-reduced-motion: reduce)");
const TAU=Math.PI*2,ZOOM=1.16;
const LOOK_YAW=12,LOOK_PITCH=8,EYES_FOLLOW_MS=72,HEAD_FOLLOW_MS=190,LOOK_REACH=360;
const TRANSITION_MS=420,GREETING_MS=620,GREET_AT=180,SETTLE_AT=2200;
const GAPS={calm:[6800,5300,7900,6100],normal:[5100,7200,4300,6400,5600],bright:[3900,5700,4500,6900],sleepy:[7600,9100,6800]};
const hash=text=>{let v=0x811c9dc5;for(const b of new TextEncoder().encode(text))v=Math.imul(v^b,0x01000193)>>>0;return v;};
const seed=hash(M.id);
const easeQuick=t=>1-(1-t)**4;
const easeGentle=t=>t*t*t*(t*(6*t-15)+10);
const roundAway=v=>Math.sign(v)*Math.round(Math.abs(v));
const rest=()=>({yaw:0,pitch:0,lift:0,gaze:[0,0],blink:0,wide:0,lid:0,worry:0,smile:0});
const mix=(from,to,t)=>{const o={};for(const k in to)o[k]=k==="gaze"?[from.gaze[0]+(to.gaze[0]-from.gaze[0])*t,from.gaze[1]+(to.gaze[1]-from.gaze[1])*t]:from[k]+(to[k]-from[k])*t;return o;};

function blinkAt(ms){
	const gaps=GAPS[M.temper]||GAPS.normal,length=M.temper==="sleepy"?320:205;
	const cycle=gaps.reduce((a,b)=>a+b,0),t=(ms+seed%cycle)%cycle;
	let end=0;
	for(const gap of gaps){
		end+=gap;
		const span=Math.min(length,gap);
		if(t>=end-span&&t<end){const p=(t-(end-span))/span;return p<.23?easeQuick(p/.23):p<.39?1:1-easeGentle((p-.39)/.61);}
	}
	return 0;
}
const AROUND=[[0,0],[.8,-.2],[0,0],[-.7,.3],[0,0],[.3,.6]];
function glance(ms,period,travel,points){
	const t=ms+seed%period,step=Math.floor(t/period),k=easeGentle(Math.min((t%period)/travel,1));
	const from=points[(step+points.length-1)%points.length],to=points[step%points.length];
	return [from[0]+(to[0]-from[0])*k,from[1]+(to[1]-from[1])*k];
}
function idlePose(mood,ms,eyes,head){
	const looking={...rest(),yaw:head[0]*LOOK_YAW,pitch:head[1]*LOOK_PITCH,gaze:[eyes[0]*.08,eyes[1]*.06],blink:blinkAt(ms)};
	if(mood==="done")return {...looking,pitch:looking.pitch-2,smile:1,blink:0};
	if(mood==="blocked"){
		const out={...looking,pitch:looking.pitch+4,gaze:[looking.gaze[0],looking.gaze[1]+.04],lid:.1,worry:1};
		const t=(ms+seed%3400)%3400;
		if(t<520){const p=t/520;out.yaw+=Math.sin(p*TAU*2)*6*(1-p);}
		return out;
	}
	const g=glance(ms,3100,260,AROUND);
	return {...looking,yaw:looking.yaw+g[0]*4,pitch:looking.pitch+g[1]*3,gaze:[looking.gaze[0]+g[0]*.08,looking.gaze[1]+g[1]*.05]};
}
function greet(mood,p,out){
	const arc=Math.sin(p*Math.PI);
	if(mood==="done")out.lift-=arc*.06;
	else if(mood==="blocked")out.yaw+=Math.sin(p*TAU*2)*7*(1-p);
}

// Whole cells only: 1 is body, 2 is eye.
function raster(p){
	const f=Math.fround,rad=Math.PI/180,yaw=p.yaw*rad,pitch=p.pitch*rad,g=grid;
	const cell=2/g/ZOOM,depth=.9*Math.min(M.a,M.b);
	const a=M.a*(1-.08*Math.sin(yaw)**2);
	const centreY=M.dy+roundAway(p.lift/cell)*cell;
	const inside=(qx,qy)=>{
		const along=Math.min(1,Math.max(-1,qy/M.b)),half=a*(1-M.taper*(.5-.5*along));
		return f(Math.abs(qx/half)**M.n+Math.abs(qy/M.b)**M.n)<=1;
	};
	const out=new Uint8Array(g*g);
	for(let y=0;y<g;y++)for(let x=0;x<g;x++){
		if(inside(((x+.5)/g*2-1)/ZOOM,((y+.5)/g*2-1)/ZOOM-centreY))out[y*g+x]=1;
	}
	const bodies=out.slice();
	const solid=(x,y)=>x>=0&&y>=0&&x<g&&y<g&&bodies[y*g+x]===1;
	const minSide=2/g*1.05/ZOOM,owner=new Uint8Array(g*g);
	M.eyes.forEach((eye,n)=>{
		const id=n+1,u=eye.x/M.a,v=eye.y/M.b;
		const z0=depth*Math.sqrt(Math.max(1-u*u-v*v,.05));
		const x1=eye.x*Math.cos(yaw)+z0*Math.sin(yaw),z1=-eye.x*Math.sin(yaw)+z0*Math.cos(yaw);
		const y2=eye.y*Math.cos(pitch)+z1*Math.sin(pitch),z2=-eye.y*Math.sin(pitch)+z1*Math.cos(pitch);
		if(z2<.12*depth)return;
		const squeeze=(turned,stillAngle)=>Math.min(1.2,Math.max(.6,Math.cos(turned)/Math.cos(stillAngle)));
		const grow=1+p.wide,shut=p.blink>.8,slit=eye.h*ZOOM*g/2<2.5;
		const w=Math.max(eye.w*grow*squeeze(Math.atan2(x1,z1),Math.atan2(eye.x,z0))*(shut&&slit?.7:1),minSide);
		const h=Math.max(eye.h*grow*squeeze(Math.atan2(y2,z2),Math.atan2(eye.y,z0))*(1-p.blink),minSide);
		const cx=((x1+p.gaze[0])*ZOOM+1)/2*g;
		let wc=Math.max(1,roundAway(w*ZOOM*g/2));
		if(wc%2!==((roundAway(cx*2)%2)+2)%2){wc+=w*ZOOM*g/2>wc?1:-1;wc=Math.max(1,wc);}
		const hc=Math.max(1,roundAway(h*ZOOM*g/2));
		const cy=((y2+p.gaze[1]+centreY)*ZOOM+1)/2*g;
		const x0=Math.floor(cx-wc/2+.5),y0=Math.floor(cy-hc/2+.5);
		const put=(xx,yy)=>{
			for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
				const x=xx+dx,y=yy+dy;
				if(x>=0&&y>=0&&x<g&&y<g&&owner[y*g+x]!==0&&owner[y*g+x]!==id)return;
			}
			if([[0,0],[1,0],[-1,0],[0,1],[0,-1]].every(([dx,dy])=>solid(xx+dx,yy+dy))){out[yy*g+xx]=2;owner[yy*g+xx]=id;}
		};
		if(p.smile>.5){
			const aw=wc<3?wc+2:wc,xs=x0-Math.trunc((aw-wc)/2),top=y0+Math.trunc(hc/4);
			for(let xx=xs+1;xx<xs+aw-1;xx++)put(xx,top);
			for(let yy=top+1;yy<=top+Math.max(1,Math.trunc(hc/4));yy++){put(xs,yy);put(xs+aw-1,yy);}
			return;
		}
		const lowered=Math.min(hc-1,roundAway(hc*p.lid*.7)),outerLeft=eye.x<0,round=wc>=3&&hc>=3&&wc+hc>=7;
		for(let yy=y0;yy<y0+hc;yy++)for(let xx=x0;xx<x0+wc;xx++){
			const outward=wc>1?(outerLeft?x0+wc-1-xx:xx-x0)/(wc-1):0;
			const lid=y0+Math.min(hc-1,lowered+roundAway(outward*hc*.5*p.worry));
			const corner=(xx===x0||xx===x0+wc-1)&&((yy===y0&&lowered===0)||yy===y0+hc-1);
			if(yy<lid||(corner&&round)||xx<0||yy<0||xx>=g||yy>=g)continue;
			put(xx,yy);
		}
	});
	return out;
}
// One rectangle per run of `kind` in a row, matching the server's paths.
function cellPath(cells,kind){
	let d="";
	for(let y=0;y<grid;y++){
		let x=0;
		while(x<grid){
			if(cells[y*grid+x]!==kind){x++;continue;}
			const start=x;
			while(x<grid&&cells[y*grid+x]===kind)x++;
			d+=`M${start} ${y}h${x-start}v1h${start-x}z`;
		}
	}
	return d;
}

const first=svg.dataset.mood,then=svg.dataset.then;
let eyes=[0,0],head=[0,0],target=[0,0],frame=0,last=0,drawn="",start=performance.now(),settled=null;
function pose(ms){
	if(then&&ms>=SETTLE_AT){
		settled??=idlePose(first,SETTLE_AT,eyes,head);
		const out=idlePose(then,ms,eyes,head),since=ms-SETTLE_AT;
		return since<TRANSITION_MS?mix(settled,out,easeGentle(since/TRANSITION_MS)):out;
	}
	const out=idlePose(first,ms,eyes,head),since=ms-GREET_AT;
	if(since>=0&&since<GREETING_MS)greet(first,since/GREETING_MS,out);
	return out;
}
function tick(now){
	frame=0;
	const dt=last?Math.min(64,now-last):16;
	last=now;
	const ease=(from,span)=>{const k=1-Math.exp(-dt/span);return [from[0]+(target[0]-from[0])*k,from[1]+(target[1]-from[1])*k];};
	eyes=ease(eyes,EYES_FOLLOW_MS);head=ease(head,HEAD_FOLLOW_MS);
	const cells=raster(pose(now-start)),data=[cellPath(cells,1),cellPath(cells,2)],key=data.join("|");
	if(key!==drawn){drawn=key;paths.forEach((el,i)=>el.setAttribute("d",data[i]));}
	wake();
}
function wake(){
	if(frame)return;
	if(document.hidden||reduce.matches){last=0;return;}
	frame=requestAnimationFrame(tick);
}
const look=(x,y)=>{
	const box=svg.getBoundingClientRect();
	target=x===null?[0,0]:[Math.max(-1,Math.min(1,(x-(box.left+box.width/2))/LOOK_REACH)),Math.max(-1,Math.min(1,(y-(box.top+box.height/2))/LOOK_REACH))];
};
addEventListener("pointermove",e=>look(e.clientX,e.clientY),{passive:true});
document.documentElement.addEventListener("pointerleave",()=>look(null));
addEventListener("blur",()=>look(null));
document.addEventListener("visibilitychange",wake);
reduce.addEventListener("change",()=>{
	if(reduce.matches){cancelAnimationFrame(frame);frame=0;drawn="";paths.forEach((el,i)=>el.setAttribute("d",still[i]));}
	wake();
});
wake();
})();
