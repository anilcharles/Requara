(()=>{
const $=s=>document.querySelector(s),$$=s=>document.querySelectorAll(s);
const B=document.documentElement.dataset.base;
const RM=matchMedia('(prefers-reduced-motion: reduce)').matches;
const io=new IntersectionObserver(es=>es.forEach(e=>{if(e.isIntersecting){e.target.classList.add('in','drawn');io.unobserve(e.target)}}),{threshold:.15});
$$('.rv').forEach(el=>{const sib=[...el.parentElement.children].filter(x=>x.classList.contains('rv'));el.style.setProperty('--i',Math.min(sib.indexOf(el),5));io.observe(el)});
$$('.sec,.close,.anat,.facts').forEach(el=>io.observe(el));

/* theme follows the system; dark unless the system asks for light */
const LQ=matchMedia('(prefers-color-scheme: light)');
const hv=$('#hv'),pp=$('#pp');
function heroSrc(t){if(!hv)return;const sfx=t==='light'?'-light':'';const want=B+'media/hero'+sfx+'.webm';
  if(hv.dataset.cur===want)return;hv.dataset.cur=want;const was=!hv.paused||!hv.dataset.started;
  hv.poster=B+'media/hero'+sfx+'-poster.png';hv.innerHTML='<source src="'+want+'" type="video/webm"><source src="'+B+'media/hero'+sfx+'.mp4" type="video/mp4">';
  hv.load();if(poster)poster.src=hv.poster;if(was&&!RM)hv.play().catch(()=>{})}
let poster=null;
function applyTheme(){const t=LQ.matches?'light':'dark';const h=document.documentElement;
  if(h.dataset.theme!==t&&!RM){h.classList.add('theming');setTimeout(()=>h.classList.remove('theming'),300)}
  h.dataset.theme=t;$$('.shot-web').forEach(i=>i.src=B+'img/web-'+t+'.png');$$('.shot-desk').forEach(i=>i.src=B+'img/desktop-'+t+'.png');heroSrc(t)}
LQ.addEventListener('change',applyTheme);

/* hero video: autoplay muted loop; reduced motion = poster only */
if(hv){
  const PAUSE='<svg viewBox="0 0 14 14" aria-hidden="true"><rect x="2" y="1" width="3.5" height="12"/><rect x="8.5" y="1" width="3.5" height="12"/></svg>',PLAY='<svg viewBox="0 0 14 14" aria-hidden="true"><path d="M3 1l10 6-10 6z"/></svg>';
  const setPP=()=>{const p=hv.paused;pp.innerHTML=p?PLAY:PAUSE;pp.setAttribute('aria-label',p?'Play video':'Pause video')};
  if(RM){hv.pause();hv.hidden=true;pp.parentElement.hidden=true;poster=document.createElement('img');poster.className='poster';poster.src=hv.poster;poster.alt='The Requara web app with the List users response from Production';hv.after(poster)}
  applyTheme();
  if(!RM){hv.dataset.started='1';hv.play().catch(()=>{}).finally(setPP)}
  pp.onclick=()=>{hv.paused?hv.play():hv.pause();setTimeout(setPP,30)};
  hv.addEventListener('play',setPP);hv.addEventListener('pause',setPP);
}else applyTheme();

$$('[data-t]').forEach(b=>b.onclick=()=>{$$('[data-t]').forEach(x=>x.setAttribute('aria-selected',x===b));$('#t-compose').hidden=b.dataset.t!=='compose';$('#t-helm').hidden=b.dataset.t!=='helm'});
$$('.copy').forEach(b=>b.onclick=()=>{const t=b.closest('.code').querySelector('pre:not([hidden])').innerText;navigator.clipboard?.writeText(t).catch(()=>{});
  b.textContent='Copied';b.classList.add('ok');clearTimeout(b._t);b._t=setTimeout(()=>{b.textContent='Copy';b.classList.remove('ok')},1400)});

/* docs: indicator follows the section in view */
const dnav=$('.dnav nav');
if(dnav){
  const ind=document.createElement('i');ind.className='dind';dnav.prepend(ind);
  const moveInd=a=>{if(!a||!a.offsetHeight)return;ind.style.height=a.offsetHeight+'px';ind.style.transform='translateY('+a.offsetTop+'px)'};
  const links=[...dnav.querySelectorAll('a')];
  const setCur=id=>{links.forEach(x=>x.toggleAttribute('aria-current',x.getAttribute('href')==='#'+id));const a=links.find(x=>x.hasAttribute('aria-current'));if(a){moveInd(a);$('#dcur').textContent=a.textContent}};
  links.forEach(a=>a.addEventListener('click',e=>{e.preventDefault();const id=a.getAttribute('href').slice(1);document.getElementById(id).scrollIntoView({behavior:RM?'auto':'smooth'});history.replaceState(null,'','#'+id);setCur(id);
    if(matchMedia('(max-width:720px)').matches){$('.dnav').classList.remove('open');$('#dtoggle').setAttribute('aria-expanded','false')}}));
  const spy=new IntersectionObserver(es=>{const v=es.filter(e=>e.isIntersecting);if(v.length)setCur(v[0].target.id)},{rootMargin:'-10% 0px -75% 0px'});
  links.forEach(a=>spy.observe(document.getElementById(a.getAttribute('href').slice(1))));
  requestAnimationFrame(()=>moveInd($('.dnav a[aria-current]')));
  $('#dtoggle').onclick=e=>{const d=$('.dnav'),o=d.classList.toggle('open');e.currentTarget.setAttribute('aria-expanded',o);e.currentTarget.lastChild.textContent=o?'−':'+';if(o)moveInd($('.dnav a[aria-current]'))};
}

/* anatomy: composed line by line when it scrolls into view */
const spec=$('#spec');
if(spec){const rows=[...spec.querySelectorAll('li')];const wait=ms=>new Promise(r=>setTimeout(r,ms));
  async function compose(){for(const r of rows){if(r.classList.contains('res')&&!r.previousElementSibling.classList.contains('res'))await wait(500);r.classList.add('in');await wait(r.classList.contains('gap')?120:220)}}
  if(RM)rows.forEach(r=>r.classList.add('in'));
  else document.fonts.ready.then(()=>{const o=new IntersectionObserver(es=>{if(es[0].isIntersecting){o.disconnect();compose()}},{threshold:.4});o.observe(spec)});}

const sh=$('#sheet'),mb=$('#mbtn');mb.onclick=()=>{sh.hidden=false;mb.setAttribute('aria-expanded','true');$('#mclose').focus()};
$('#mclose').onclick=()=>{sh.hidden=true;mb.setAttribute('aria-expanded','false');mb.focus()};
sh.querySelectorAll('a').forEach(a=>a.addEventListener('click',()=>{sh.hidden=true;mb.setAttribute('aria-expanded','false')}));
const wc=$('.web-crop-host');if(wc){const mq=matchMedia('(max-width:720px)'),upd=()=>wc.classList.toggle('web-crop',mq.matches);upd();mq.addEventListener('change',upd)}
})();
