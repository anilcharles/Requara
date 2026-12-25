(()=>{
const $=s=>document.querySelector(s),$$=s=>document.querySelectorAll(s);
const B=document.documentElement.dataset.base;
/* the beta tree is built under /beta/ and lists prereleases; stable lists the rest */
const BETA=/\/beta\/$/.test(B);
const RM=matchMedia('(prefers-reduced-motion: reduce)').matches;
const io=new IntersectionObserver(es=>es.forEach(e=>{if(e.isIntersecting){e.target.classList.add('in','drawn');io.unobserve(e.target)}}),{threshold:.15});
$$('.rv').forEach(el=>{const sib=[...el.parentElement.children].filter(x=>x.classList.contains('rv'));el.style.setProperty('--i',Math.min(sib.indexOf(el),5));io.observe(el)});
$$('.sec,.close,.facts').forEach(el=>io.observe(el));

/* theme follows the system (dark unless it asks for light) until the header button picks one, which is remembered */
const LQ=matchMedia('(prefers-color-scheme: light)');
const sys=()=>LQ.matches?'light':'dark',tb=$('#tbtn');
let pick=null;try{const s=localStorage.getItem('rq-theme');if(s==='light'||s==='dark')pick=s}catch(e){}
const hv=$('#hv'),pp=$('#pp');
const still=document.querySelector('.screen .still');
/* the caption under the video names the scene that is playing (hero.vtt, written with the video) */
function sceneCaptions(){const now=$('#hero-now'),tr=hv.querySelector('track').track;tr.mode='hidden';
  tr.oncuechange=()=>{const c=tr.activeCues&&tr.activeCues[0];if(c&&!RM)now.textContent=c.text}}
function heroSrc(t){if(!hv)return;const sfx=t==='light'?'-light':'';const want=B+'media/hero'+sfx+'.webm';
  if(hv.dataset.cur===want)return;hv.dataset.cur=want;const was=!hv.paused||!hv.dataset.started;
  hv.poster=B+'media/hero'+sfx+'-poster.png';hv.innerHTML='<source src="'+want+'" type="video/webm"><source src="'+B+'media/hero'+sfx+'.mp4" type="video/mp4"><track kind="metadata" src="'+B+'media/hero'+sfx+'.vtt">';
  sceneCaptions();
  hv.load();if(still&&!still.hidden)still.src=B+'media/hero'+sfx+'-still.png';if(was&&!RM)hv.play().catch(()=>{})}
function applyTheme(){const t=pick||sys();const h=document.documentElement;
  tb.setAttribute('aria-label','Switch to '+(t==='light'?'dark':'light')+' theme');
  if(h.dataset.theme!==t&&!RM){h.classList.add('theming');setTimeout(()=>h.classList.remove('theming'),300)}
  h.dataset.theme=t;$$('.shot-web').forEach(i=>i.src=B+'img/web-'+t+'.png');$$('.shot-desk').forEach(i=>i.src=B+'img/desktop-'+t+'.png');heroSrc(t)}
LQ.addEventListener('change',applyTheme);
/* picking the system's own theme goes back to following it */
tb.onclick=()=>{const t=document.documentElement.dataset.theme==='light'?'dark':'light';pick=t===sys()?null:t;
  try{pick?localStorage.setItem('rq-theme',pick):localStorage.removeItem('rq-theme')}catch(e){}applyTheme()};

/* self-host diagram (approved design): drawn into [data-dia] on Home */
{
const N=(x,y,w,t,d,c='')=>{const l=[].concat(d);return `<g class="n ${c}"><rect x="${x}" y="${y}" width="${w}" height="${46+18*l.length}" rx="8"/><text class="t" x="${x+16}" y="${y+28}">${t}</text>${l.map((v,i)=>`<text class="d" x="${x+16}" y="${y+48+18*i}">${v}</text>`).join('')}</g>`};
/* every store Requara can keep secrets in, none put first by the drawing */
const STORES=['OpenBao · Vault','Kubernetes Secrets','AWS · Azure · Google'];
const BODIES=['large response bodies','S3-compatible · Azure Blob'],BACKUP=['volume · database copy','S3-compatible · SFTP'];
const desk=`<svg class="dia-d" viewBox="0 0 1040 512" role="img" aria-label="Self-host diagram: clients reach requara on port 8080; requara uses a PostgreSQL database, object storage (S3-compatible or Azure Blob) and a secret store (OpenBao, Vault, Kubernetes Secrets, AWS, Azure or Google), and writes backups">
<path class="ln" d="M520 74 V150"/><text class="lb" x="530" y="118">HTTPS :8080</text>
<path class="ln o" d="M640 174 L780 142"/><path class="ln o" d="M640 196 L780 222"/>
<path class="ln" d="M520 214 V280 M520 280 H190 V300 M520 280 V300 M520 280 H850 V300"/>
<path class="ln o" d="M190 364 V420"/><text class="lb" x="200" y="397">pg_dump before each migration</text>
${N(320,10,400,'Browser · Desktop · requara-cli','your people and CI')}
${N(400,150,240,'requara','Rust server · web UI · API','m')}
${N(780,110,250,'Identity provider','OIDC · SAML · email','v')}
${N(780,190,250,'Your APIs','requests · monitors','v')}
${N(70,300,240,'database','PostgreSQL · data')}
${N(400,300,240,'secret store',STORES)}
${N(730,300,240,'object storage',BODIES)}
${N(70,420,300,'backups',BACKUP,'v')}
</svg>`;
/* phone: one column, backups hanging under postgres as on the wide diagram */
const mob=`<svg class="dia-m" viewBox="0 0 320 628" role="img" aria-label="Self-host diagram: clients reach requara on port 8080; requara uses a PostgreSQL database, object storage (S3-compatible or Azure Blob) and a secret store (OpenBao, Vault, Kubernetes Secrets, AWS, Azure or Google); the database is backed up">
<path class="ln" d="M160 74 V110 M160 174 V200 M40 200 H160 M40 200 V568 M40 260 H60 M40 450 H60 M40 568 H60"/>
<path class="ln o" d="M180 292 V318"/>
${N(20,10,280,'Browser · Desktop · CLI',':8080')}${N(40,110,240,'requara','Rust server','m')}
${N(60,228,240,'database','PostgreSQL · data')}${N(60,318,240,'backups',BACKUP,'v')}
${N(60,418,240,'secret store',STORES)}${N(60,536,240,'object storage',BODIES)}</svg>`;
document.querySelectorAll('[data-dia]').forEach(d=>d.innerHTML=desk+mob);
}
/* hero video: autoplay muted loop; reduced motion = poster only */
if(hv){
  const PAUSE='<svg viewBox="0 0 14 14" aria-hidden="true"><rect x="2" y="1" width="3.5" height="12"/><rect x="8.5" y="1" width="3.5" height="12"/></svg>',PLAY='<svg viewBox="0 0 14 14" aria-hidden="true"><path d="M3 1l10 6-10 6z"/></svg>';
  const setPP=()=>{const p=hv.paused;pp.innerHTML=(p?PLAY:PAUSE)+'<span>'+(p?'Play':'Pause')+'</span>';pp.setAttribute('aria-label',p?'Play video':'Pause video')};
  const stillSrc=()=>B+'media/hero'+(document.documentElement.dataset.theme==='light'?'-light':'')+'-still.png';
  const showStill=()=>{hv.pause();hv.hidden=true;pp.hidden=true;still.src=stillSrc();still.hidden=false};
  hv.addEventListener('error',e=>{if(e.target.tagName==='SOURCE'&&e.target===hv.querySelector('source:last-of-type'))showStill()},true);
  if(RM)showStill();
  applyTheme();
  if(!RM){hv.dataset.started='1';hv.play().catch(()=>{}).finally(setPP)}
  pp.onclick=()=>{hv.paused?hv.play():hv.pause();setTimeout(setPP,30)};
  hv.addEventListener('play',setPP);hv.addEventListener('pause',setPP);
}else applyTheme();

/* console example: filters, tabs and Clear work like the app's Console; here the log and failed-test lines open too */
const con=$('[data-con]');
if(con){
  const all=s=>[...con.querySelectorAll(s)],rows=all('.row'),none=con.querySelector('.none');
  let cleared=false,filter='all';
  const show=id=>{rows.forEach(r=>r.setAttribute('aria-pressed',r.dataset.row===id));all('.pane').forEach(p=>p.toggleAttribute('data-off',p.dataset.pane!==id))};
  /* Logs is every line that is not a request; Errors is the failed test and the request that got an error status */
  const fits={all:()=>true,net:k=>k.includes('net'),log:k=>k.includes('log'),er:k=>k.some(x=>x.startsWith('er'))};
  const list=()=>{all('[data-f]').forEach(b=>b.setAttribute('aria-pressed',b.dataset.f===filter));
    rows.forEach(r=>r.parentElement.hidden=cleared||!fits[filter](r.parentElement.dataset.k.split(' ')));
    none.hidden=!cleared;con.querySelector('.dt').style.visibility=cleared?'hidden':'';
    const open=rows.filter(r=>!r.parentElement.hidden);
    if(open.length&&!open.some(r=>r.getAttribute('aria-pressed')==='true'))show(open[0].dataset.row)};
  rows.forEach(r=>r.onclick=()=>show(r.dataset.row));
  all('[data-f]').forEach(b=>b.onclick=()=>{filter=b.dataset.f;list()});
  con.querySelector('[data-clear]').onclick=()=>{cleared=true;list()};
  con.querySelector('[data-restore]').onclick=()=>{cleared=false;list();rows.find(r=>!r.parentElement.hidden).focus()};
  /* the picked tab stays when another request is picked; one Tab stop, arrows move along the tabs */
  const names=['Request','Response','Timing','Tests'];
  const tab=n=>{all('[data-tab]').forEach(b=>{const on=b.dataset.tab===n;b.setAttribute('aria-selected',on);b.tabIndex=on?0:-1});all('[data-panel]').forEach(p=>p.toggleAttribute('data-off',p.dataset.panel!==n))};
  all('[data-tab]').forEach(b=>{b.onclick=()=>tab(b.dataset.tab);
    b.onkeydown=e=>{const i=names.indexOf(b.dataset.tab),n={ArrowRight:(i+1)%4,ArrowLeft:(i+3)%4,Home:0,End:3}[e.key];if(n===undefined)return;e.preventDefault();tab(names[n]);b.parentElement.querySelector('[data-tab="'+names[n]+'"]').focus()}});
}

/* self-host tabs: one Tab stop; Left, Right, Home and End move between them */
const tabs=[...$$('[data-t]')];
const pickTab=b=>{tabs.forEach(x=>{x.setAttribute('aria-selected',x===b);x.tabIndex=x===b?0:-1});$('#t-compose').hidden=b.dataset.t!=='compose';$('#t-helm').hidden=b.dataset.t!=='helm'};
tabs.forEach((b,i)=>{b.tabIndex=b.getAttribute('aria-selected')==='true'?0:-1;b.onclick=()=>pickTab(b);
  b.onkeydown=e=>{const n={ArrowRight:(i+1)%tabs.length,ArrowLeft:(i-1+tabs.length)%tabs.length,Home:0,End:tabs.length-1}[e.key];if(n===undefined)return;e.preventDefault();tabs[n].focus();pickTab(tabs[n])}});
$$('.copy').forEach(b=>b.onclick=()=>{const p=b.closest('.code').querySelector('pre:not([hidden])'),ls=p.querySelectorAll('.l');
  /* line by line: innerText would drop a file's blank lines. Only a file ends in a newline: a pasted command must not run by itself */
  const t=ls.length?[...ls].map(l=>l.textContent).join('\n')+(p.closest('.code.file')?'\n':''):p.innerText;navigator.clipboard?.writeText(t).catch(()=>{});
  b.textContent='Copied';b.classList.add('ok');clearTimeout(b._t);b._t=setTimeout(()=>{b.textContent='Copy';b.classList.remove('ok')},1400)});

/* docs (#615): one page per topic; indicator on the current page, search over every page, old #d-… anchors redirect */
const dnav=$('.dnav nav');
if(dnav){
  const amap=JSON.parse($('#danchors').textContent);
  const goOld=()=>{const k=location.hash.slice(1);if(/^d-[a-z0-9-]+$/.test(k)&&amap[k]&&amap[k]!==location.pathname)location.replace(amap[k])};
  goOld();addEventListener('hashchange',goOld);
  const ind=document.createElement('i');ind.className='dind';dnav.prepend(ind);
  const moveInd=a=>{if(!a||!a.offsetHeight){ind.style.height='0';return}ind.style.height=a.offsetHeight+'px';ind.style.transform='translateY('+a.offsetTop+'px)'};
  const showCur=()=>{const c=$('.dnav a[aria-current]');moveInd(c);const d=$('.dnav');if(c&&d.scrollHeight>d.clientHeight){const cr=c.getBoundingClientRect(),vb=Math.min(d.getBoundingClientRect().bottom,innerHeight)-16;if(cr.bottom>vb)d.scrollTop+=cr.bottom-vb}};
  requestAnimationFrame(showCur);document.fonts?.ready.then(showCur);
  const idx=new Map(JSON.parse($('#dindex').textContent));const links=[...dnav.querySelectorAll('a')];
  $('#dsearch').addEventListener('keydown',e=>{if(e.key==='Escape'&&e.target.value){e.preventDefault();e.target.value='';e.target.dispatchEvent(new Event('input'))}});
  $('#dsearch').addEventListener('input',e=>{const q=e.target.value.trim().toLowerCase();
    if(q){$('.dnav').classList.add('open');$('#dtoggle').setAttribute('aria-expanded','true');$('#dtoggle').lastChild.textContent='−'}
    links.forEach(a=>a.hidden=!!q&&!(a.textContent.toLowerCase().includes(q)||(idx.get(a.getAttribute('href'))||'').includes(q)));
    dnav.querySelectorAll('h5').forEach(h=>{let n=h.nextElementSibling,any=false;while(n&&n.tagName==='A'){if(!n.hidden)any=true;n=n.nextElementSibling}h.hidden=!any});
    const n=links.filter(a=>!a.hidden).length;$('#dnone').hidden=n>0;$('#dcount').textContent=q?(n?n+(n===1?' page matches':' pages match'):'No pages match'):'';moveInd($('.dnav a[aria-current]:not([hidden])'))});
  $('#dtoggle').onclick=e=>{const d=$('.dnav'),o=d.classList.toggle('open');e.currentTarget.setAttribute('aria-expanded',o);e.currentTarget.lastChild.textContent=o?'−':'+';if(o)moveInd($('.dnav a[aria-current]'))};
}

/* Compose diagram (#334): wires drawn from the nodes' boxes; hidden at phone width, where each node says its link */
const fig=$('#arch'),svg=$('#wires');
if(fig&&svg){
const E=[
 {f:'n-cli',t:'n-rq',l:'HTTPS · port 8080',up:0},
 {f:'n-idp',t:'n-rq',l:'sign-in',up:1},
 {f:'n-api',t:'n-rq',l:'requests, monitors',up:1},
 {f:'n-rq',t:'n-pg',l:'once healthy',down:1},
 {f:'n-rq',t:'n-bao',l:'secrets',down:1},
 {f:'n-rq',t:'n-s3',l:'bodies',down:1},
 {f:'n-adm',t:'n-rq',side:1},{f:'n-rq',t:'n-bak',side:1}];
const ns='http://www.w3.org/2000/svg';
function draw(){
 if(getComputedStyle(svg).display==='none')return;
 const o=fig.getBoundingClientRect();
 const R=id=>{const r=document.getElementById(id).getBoundingClientRect();return{l:r.left-o.left,r:r.right-o.left,t:r.top-o.top,b:r.bottom-o.top,cx:(r.left+r.right)/2-o.left,cy:(r.top+r.bottom)/2-o.top}};
 [...svg.querySelectorAll('path.w,path.d,text')].forEach(n=>n.remove());
 const add=(tag,at,txt)=>{const n=document.createElementNS(ns,tag);for(const k in at)n.setAttribute(k,at[k]);if(txt)n.textContent=txt;svg.appendChild(n);return n};
 const rq=R('n-rq');
 E.forEach(e=>{
  const a=R(e.f),b=R(e.t);
  if(e.side){const y=rq.cy;const x1=e.f==='n-rq'?a.r:a.r,x2=e.f==='n-rq'?b.l:b.l;add('path',{class:'d',d:`M${x1} ${y}H${x2}`});return}
  if(e.down){
   const ym=(a.b+b.t)/2,x1=a.cx+(b.cx-a.cx)*0.18;
   add('path',{class:'w',d:`M${x1} ${a.b}V${ym}H${b.cx}V${b.t-1}`,'marker-end':'url(#ar)'});
   const rt=b.cx>o.width*0.66;add('text',{x:rt?b.cx-8:b.cx+8,y:b.t-10,'text-anchor':rt?'end':'start'},e.l);return}
  // top tier to/from requara
  const ym=a.b+34,x2=rq.cx+(a.cx-rq.cx)*0.18;
  add('path',{class:'w',d:`M${a.cx} ${a.b+1}V${ym}H${x2}V${rq.t-1}`,[e.up?'marker-start':'marker-end']:'url(#ar)'});
  const rt2=a.cx>o.width*0.66;add('text',{x:rt2?a.cx-8:a.cx+8,y:a.b+20,'text-anchor':rt2?'end':'start'},e.l);
 });
}
new ResizeObserver(draw).observe(fig);document.fonts?.ready.then(draw);
}

/* newest desktop-v* and server-v* releases from the GitHub API, cached for the session (rate limit) */
/* one GitHub call per page: callers at load share the same promise */
let relP=null;
function releases(fresh){if(fresh||!relP)relP=fetchReleases(fresh);return relP}
async function fetchReleases(fresh){
  const K='rq-rel-'+(BETA?'beta':'stable');
  if(!fresh){try{const c=JSON.parse(sessionStorage.getItem(K));if(c&&Date.now()-c.t<6e5)return c}catch(e){}}
  const r=await fetch('https://api.github.com/repos/anilcharles/Requara/releases?per_page=50',{headers:{Accept:'application/vnd.github+json'}});
  if(!r.ok)throw new Error('HTTP '+r.status);
  const list=await r.json(),c={t:Date.now(),rel:pickRelease(list,BETA),srv:pickServer(list)};
  try{sessionStorage.setItem(K,JSON.stringify(c))}catch(e){}
  return c;
}
const latestDesktop=async fresh=>(await releases(fresh)).rel;
/* self-host artifacts: the server version in place of X.Y.Z once the release is known */
const srvVer=$$('.srv-ver');
if(srvVer.length)releases(false).then(c=>{if(c.srv)srvVer.forEach(e=>e.textContent=c.srv.tag_name.replace(/^server-v/,''))},()=>{});
const hver=$('#hdr-ver'),fver=$('#ftr-ver');
const fillHdr=rel=>{if(fver&&rel){fver.textContent=' · '+rel.tag_name.replace(/^desktop-/,'');fver.hidden=false}if(hver&&rel){hver.textContent=rel.tag_name.replace(/^desktop-/,'')+' · '+new Date(rel.published_at).toLocaleDateString('en-GB',{month:'short',year:'numeric'});hver.hidden=false}};

/* the visitor's system; '' on phones and tablets (an iPad says it is a Mac, but has a touch screen) */
const ua=(navigator.userAgentData&&navigator.userAgentData.platform)||navigator.userAgent;
const OS=/Android|iPhone|iPad/i.test(ua)||(/Mac/i.test(ua)&&navigator.maxTouchPoints>1)?'':/Mac/i.test(ua)?'mac':/Win/i.test(ua)?'win':/Linux|X11/i.test(ua)?'linux':'';

/* home: the download button and the line under it name that system first; as written, they are for a Mac */
const also=$('#also');
if(also&&OS!=='mac'){
  const [btn,lead,...rest]={win:['Download for Windows','Also for','macOS','Linux','macOS Intel'],linux:['Download for Linux','Also for','macOS','Windows','macOS Intel']}[OS]||['Download','For','macOS','Windows','Linux'];
  $$('.dl-os').forEach(b=>b.textContent=btn);
  also.firstElementChild.textContent=lead;
  also.querySelectorAll('a').forEach((a,i)=>a.textContent=rest[i]);
}

/* download: newest stable desktop-v* release from the GitHub API, fetched in the browser */
const cat=$('#cat');
if(cat){
    const RULES=[
    {os:'mac',re:/_aarch64\.dmg$/,pl:'macOS',ar:'Apple silicon',fm:'Disk image',name:'macOS, Apple silicon'},
    {os:'mac-intel',re:/_x64\.dmg$/,pl:'macOS',ar:'Intel',fm:'Disk image',name:'macOS, Intel'},
    {os:'win',re:/-setup\.exe$/i,pl:'Windows',ar:'x64',fm:'Installer',name:'Windows x64'},
    {os:'win-msi',re:/\.msi$/i,pl:'Windows',ar:'x64',fm:'MSI package',name:'Windows x64'},
    {os:'linux',re:/\.AppImage$/,pl:'Linux',ar:'x86_64',fm:'AppImage',name:'Linux x86_64'},
    {os:'deb',re:/_amd64\.deb$/,pl:'Linux',ar:'amd64',fm:'Debian package',name:'Linux, Debian'},
    {os:'tar',re:/\.tar\.gz$/,pl:'Linux',ar:'x86_64',fm:'Tarball',name:'Linux x86_64'},
    {os:'arch',re:/^PKGBUILD$/,pl:'Linux',ar:'Arch',fm:'Build script',name:'Arch Linux'}];
  const esc=t=>String(t).replace(/[&<>"]/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
  const show=st=>{$('#cat-ready').hidden=st!=='ok';$('#cat-loading').hidden=st!=='load';cat.hidden=st==='err';$('#picked').hidden=st!=='ok';$('#dl-err').hidden=st!=='err';$('#dl-note').hidden=st!=='ok'};
  async function load(){
    show('load');
    try{
      const rel=await latestDesktop(true);
      if(!rel){$('#dl-err-t').textContent=(BETA?'No beta desktop release has been published yet.':'No desktop release has been published yet.');show('err');return}
      const rows=RULES.map(u=>({...u,a:rel.assets.find(a=>u.re.test(a.name))})).filter(u=>u.a);
      if(!rows.length)throw new Error('no assets');
      const det=rows.find(u=>u.os===OS);
      $('#cat-ready').innerHTML=rows.map(u=>'<tr'+(u===det?' class="det"':'')+'><td class="pl">'+u.pl+(u===det?'<small>Detected</small>':'')+'</td><td>'+u.ar+'</td><td>'+u.fm+'</td><td class="fn">'+esc(u.a.name)+'</td><td class="go"><a href="'+esc(u.a.browser_download_url)+'">Download</a></td></tr>').join('');
      $('#rel-ver').textContent=rel.tag_name.replace(/^desktop-/,'');
      $('#rel-date').textContent=new Date(rel.published_at).toLocaleDateString('en-GB',{day:'numeric',month:'short',year:'numeric'});
      $('#rel-notes').href=rel.html_url;fillHdr(rel);
      show('ok');
      if(det){$('#pk-name').textContent=det.name;$('#pk-file').textContent=det.a.name;$('#pk-go').href=det.a.browser_download_url;$('#pk-ext').textContent=(det.a.name.match(/\.[A-Za-z]+$/)||[''])[0]}
      else $('#picked').hidden=true;
      $('#dl-note').hidden=!rel.assets.some(a=>/SHA256SUMS/i.test(a.name));
    }catch(e){$('#dl-err-t').textContent='The release list from GitHub could not be loaded.';show('err')}
  }
  $('#dl-retry').onclick=load;load();
}else latestDesktop(false).then(fillHdr,()=>{});

/* Features menu: the button opens and closes it; Escape and a click elsewhere close it */
const fm=$('#fm'),fb=$('#fmbtn');
if(fm){const set=o=>{fm.classList.toggle('open',o);fm.classList.toggle('shut',!o);fb.setAttribute('aria-expanded',o)};
  fb.onclick=()=>set(!fm.classList.contains('open'));
  fm.onmouseleave=()=>fm.classList.remove('shut');
  addEventListener('keydown',e=>{if(e.key==='Escape'&&(fm.classList.contains('open')||fm.matches(':hover'))){if(fm.contains(document.activeElement))fb.focus();set(false)}});
  addEventListener('click',e=>{if(!fm.contains(e.target)){set(false);fm.classList.remove('shut')}});
  fm.addEventListener('focusout',e=>{if(e.relatedTarget&&!fm.contains(e.relatedTarget))set(false)});}

const sh=$('#sheet'),mb=$('#mbtn');mb.onclick=()=>{sh.hidden=false;mb.setAttribute('aria-expanded','true');$('#mclose').focus()};
$('#mclose').onclick=()=>{sh.hidden=true;mb.setAttribute('aria-expanded','false');mb.focus()};
sh.querySelectorAll('a').forEach(a=>a.addEventListener('click',()=>{sh.hidden=true;mb.setAttribute('aria-expanded','false')}));
const wc=$('.web-crop-host');if(wc){const mq=matchMedia('(max-width:720px)'),upd=()=>wc.classList.toggle('web-crop',mq.matches);upd();mq.addEventListener('change',upd)}
})();
