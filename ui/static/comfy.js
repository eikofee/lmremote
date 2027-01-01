'use strict';
const labels={ready:'● Prêt',starting:'◐ Démarrage…',stopped:'○ Arrêté',external:'● Lancé hors de cette application',unconfigured:'⚠ Non configuré'};
let shown=0,cbusy=false;
const visible=()=>!$('comfy').hidden&&!document.hidden;
async function poll(){
  try{
    const s=await (await api('/api/services/comfyui/status')).json();
    $('cstate').textContent=s.detail||labels[s.state];
    $('clog').textContent=s.log;
    $('cstart').disabled=cbusy||s.state!=='stopped';
    $('cstop').disabled=cbusy||!['ready','starting'].includes(s.state);
    $('clink').hidden=!(s.link&&['ready','external'].includes(s.state));
    if(s.link)$('clink').href=s.link;
  }catch(e){$('cstate').textContent=e.message}
}
async function gallery(reset){
  if(reset){shown=0;$('gallery').replaceChildren()}
  try{
    const r=await (await api('/api/services/comfyui/outputs?offset='+shown)).json();
    for(const name of r.files){
      const url='/output/comfyui/'+name.split('/').map(encodeURIComponent).join('/');
      const ext=name.split('.').pop().toLowerCase();
      const tag=['mp4','webm'].includes(ext)?'video':['wav','mp3','flac'].includes(ext)?'audio':'img';
      const el=document.createElement(tag);el.src=url;el.title=name;
      const card=document.createElement('div');
      if(tag==='img'){
        el.loading='lazy';el.alt=name;
        const a=document.createElement('a');a.href=url;a.target='_blank';a.append(el);card.append(a);
      }else{el.controls=true;el.preload='metadata';card.append(el)}
      const dl=document.createElement('a');
      dl.className='dl';dl.href=url;dl.download=name.split('/').pop();dl.textContent='⬇ Télécharger';
      card.append(dl);$('gallery').append(card);
    }
    shown+=r.files.length;$('count').textContent=r.total+' fichier(s)';$('more').hidden=shown>=r.total;
  }catch(e){$('count').textContent=e.message}
}
async function control(what){
  cbusy=true;$('cstart').disabled=$('cstop').disabled=true;
  let err;try{await api('/api/services/comfyui/'+what,{})}catch(e){err=e.message}
  cbusy=false;await poll();if(err)$('cstate').textContent=err;
}
$('cstart').onclick=()=>control('start');
$('cstop').onclick=()=>{if(confirm('Arrêter ComfyUI ? Une génération en cours sera perdue.'))control('stop')};
$('reload').onclick=()=>gallery(true);
$('more').onclick=()=>gallery(false);
for(const b of document.querySelectorAll('[data-tab]'))b.onclick=()=>{
  for(const o of document.querySelectorAll('[data-tab]')){o.setAttribute('aria-selected',o===b);$(o.dataset.tab).hidden=o!==b}
  if(b.dataset.tab==='comfy'){poll();gallery(true)}
};
setInterval(()=>{if(visible()&&!cbusy)poll()},3000);
