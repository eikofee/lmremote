'use strict';
const $=id=>document.getElementById(id);
let models=[],chatId=null,images=[],busy=false,generating=false,sending=false;

const store={get(k){try{return JSON.parse(localStorage.getItem(k))}catch{return null}},set(k,v){try{localStorage.setItem(k,JSON.stringify(v))}catch{}}};
const status=t=>$('status').textContent=t;
const current=()=>models.find(m=>m.key===$('model').value);
const el=(tag,props)=>Object.assign(document.createElement(tag),props);

async function api(path,body){
  const r=await fetch(path,body&&{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
  if(!r.ok){const t=await r.text();let m=t;try{m=JSON.parse(t).error}catch{}throw new Error(m)}
  return r;
}

// Markdown : le HTML brut est affiché tel quel, le reste est nettoyé par DOMPurify
const esc=s=>s.replace(/[&<>"]/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
marked.use({gfm:true,breaks:true,renderer:{html:t=>esc(t.text)}});
DOMPurify.addHook('afterSanitizeAttributes',n=>{if(n.tagName==='A'){n.target='_blank';n.rel='noopener noreferrer'}});
function markdown(node,text){
  node.innerHTML=DOMPurify.sanitize(marked.parse(text),{FORBID_TAGS:['style','form']});
  for(const pre of node.querySelectorAll('pre')){
    if(!navigator.clipboard)break; // indisponible en HTTP hors localhost
    const b=el('button',{type:'button',className:'copy',textContent:'Copier'}),code=pre.textContent;
    b.onclick=()=>navigator.clipboard.writeText(code).then(()=>b.textContent='Copié');
    pre.before(b);
  }
}

function buttons(){
  const m=current(),on=!!(m&&m.loaded_instances.length);
  $('load').disabled=busy||generating||!m||on;
  $('unload').disabled=busy||generating||!on;
  $('load').hidden=on;$('unload').hidden=!on;
  $('send').classList.toggle('stop',generating);
  $('send').textContent=generating?'Stop':'Envoyer';
  $('send').setAttribute('aria-label',generating?'Arrêter':'Envoyer');
  $('send').disabled=busy;
  $('attach').disabled=!m?.capabilities?.vision;
}
const loadedCtx=()=>current()?.loaded_instances[0]?.config?.context_length;
const loadedText=()=>{const m=current();if(!m)return'';const c=loadedCtx();return m.loaded_instances.length?'● Chargé'+(c?` · contexte ${c.toLocaleString('fr')}`:''):'○ Non chargé'};
function contextChoices(){
  const m=current(),max=m?.max_context_length||131072,saved=store.get('ctx:'+m?.key);
  const opts=[4096,8192,16384,32768,65536,131072,262144].filter(n=>n<=max);
  $('ctx').replaceChildren(new Option('défaut',''),...opts.map(n=>new Option(n>=1024?`${n/1024} k`:n,n)));
  if(opts.includes(saved))$('ctx').value=saved;
}
function modelChanged(){
  const m=current(),r=m?.capabilities?.reasoning;
  $('rwrap').hidden=!r;
  if(r){
    $('reasoning').replaceChildren(new Option('auto ('+r.default+')',''),...r.allowed_options.map(o=>new Option(o,o)));
    const saved=store.get('reasoning:'+m.key);
    if(r.allowed_options.includes(saved))$('reasoning').value=saved;
  }
  if(!m?.capabilities?.vision){images=[];thumbs()}
  $('cwrap').hidden=!m||!!m.loaded_instances.length;contextChoices();
  buttons();
  if(!generating&&m)status(loadedText());
}
async function refresh(){
  try{
    const sel=$('model').value;
    models=(await (await api('/api/models')).json()).models.filter(m=>m.type==='llm');
    $('model').replaceChildren(...models.map(m=>new Option((m.loaded_instances.length?'● ':'')+m.display_name+' ('+(m.size_bytes/1e9).toFixed(1)+' Go)',m.key)));
    const pick=models.find(m=>m.key===sel)||models.find(m=>m.loaded_instances.length)||models[0];
    if(pick){$('model').value=pick.key;modelChanged()}else status('Aucun modèle trouvé');
  }catch(e){status(e.message)}
}
async function action(label,fn){
  busy=true;buttons();status(label);
  let err;try{await fn()}catch(e){err=e.message}
  busy=false;await refresh();if(err)status(err);
}
$('load').onclick=()=>action('Chargement…',()=>api('/api/load',$('ctx').value?{model:current().key,context_length:+$('ctx').value}:{model:current().key}));
$('ctx').onchange=()=>store.set('ctx:'+current().key,+$('ctx').value||null);
$('unload').onclick=()=>action('Déchargement…',async()=>{for(const i of current().loaded_instances)await api('/api/unload',{instance_id:i.id})});
$('model').onchange=modelChanged;
$('reasoning').onchange=()=>store.set('reasoning:'+current().key,$('reasoning').value);

// Tools
const enabled=new Set(store.get('tools')||[]);
const selectedTools=()=>[...$('tools').querySelectorAll('input:checked')].map(i=>i.value);
function countTools(){$('toolsbtn').textContent=`Tools (${selectedTools().length})`}
async function loadTools(){
  try{
    const r=await (await api('/api/tools')).json();
    $('tools').replaceChildren(...r.tools.map(id=>{
      const label=el('label',{}),box=el('input',{type:'checkbox',value:id,checked:enabled.has(id)});
      box.onchange=()=>{box.checked?enabled.add(id):enabled.delete(id);store.set('tools',[...enabled]);countTools()};
      label.append(box,' '+id);return label;
    }));
    if(!r.tools.length)$('tools').textContent=r.error||'Aucun serveur MCP dans '+r.path;
    countTools();
  }catch(e){$('tools').textContent=e.message}
}
$('toolsbtn').onclick=()=>{$('tools').hidden=!$('tools').hidden;if(!$('tools').hidden)loadTools()};

// Images, réduites avant envoi
function thumbs(){
  $('thumbs').replaceChildren(...images.map((src,i)=>{
    const b=el('button',{type:'button',title:'Retirer'});b.append(el('img',{src,alt:'image jointe'}));
    b.onclick=()=>{images.splice(i,1);thumbs()};return b;
  }));
}
async function addImage(file){
  try{
    const bmp=await createImageBitmap(file),k=Math.min(1,1600/Math.max(bmp.width,bmp.height));
    const c=el('canvas',{width:Math.round(bmp.width*k),height:Math.round(bmp.height*k)}),x=c.getContext('2d');
    x.fillStyle='#fff';x.fillRect(0,0,c.width,c.height);x.drawImage(bmp,0,0,c.width,c.height);
    images.push(c.toDataURL('image/jpeg',.9));thumbs();
  }catch{status('Image illisible')}
}
$('attach').onclick=()=>$('file').click();
$('file').onchange=async()=>{for(const f of $('file').files)await addImage(f);$('file').value=''};
$('input').onpaste=e=>{if($('attach').disabled)return;for(const f of e.clipboardData.files)if(f.type.startsWith('image/'))addImage(f)};

// Messages
function scroll(force){const l=$('log');if(force||l.scrollHeight-l.scrollTop-l.clientHeight<80)l.scrollTop=l.scrollHeight}
function bubble(msg,isLive){
  const box=el('div',{className:'msg '+msg.role+(isLive?' live':'')});
  for(const src of msg.images||[])box.append(el('img',{src,alt:'image'}));
  const think=el('details',{hidden:!msg.reasoning}),thought=el('div',{className:'thought'}),tools=el('div',{}),text=el('div',{className:'md'});
  think.append(el('summary',{textContent:'Réflexion'}),thought);thought.textContent=msg.reasoning||'';
  box.append(think,tools,text);$('log').append(box);
  let auto=false;
  const v={
    reason(t){
      msg.reasoning=(msg.reasoning||'')+t;thought.textContent=msg.reasoning;
      if(think.hidden){think.hidden=false;if(isLive&&!msg.text){think.open=auto=true}}
      if(think.open)thought.scrollTop=thought.scrollHeight;
    },
    tool(t){
      const d=el('details',{});
      d.append(el('summary',{textContent:(t.error?'⚠ ':'🔧 ')+t.name}),el('pre',{textContent:JSON.stringify(t.args??{},null,1)+(t.output||t.error?'\n→ '+String(t.output||t.error).slice(0,4000):'')}));
      tools.append(d);
    },
    text(){if(msg.text&&auto){think.open=auto=false}markdown(text,msg.text||'')}
  };
  if(isLive&&msg.reasoning&&!msg.text)think.open=auto=true;
  if(msg.role==='assistant'&&navigator.clipboard){
    const b=el('button',{type:'button',className:'msgcopy',textContent:'Copier'});
    b.onclick=()=>navigator.clipboard.writeText(msg.text||'').then(()=>{b.textContent='Copié';setTimeout(()=>b.textContent='Copier',1500)});
    box.append(b);
  }
  (msg.tools||[]).forEach(v.tool);v.text();
  return v;
}

// Suivi de la réponse en cours. La génération tourne sur le PC : se reconnecter reprend où on en est.
let live=null;
function detach(){if(live){const l=live;live=null;l.ctrl.abort()}}
function tokens(st){
  if(!st)return loadedText();
  const used=(st.input_tokens||0)+(st.total_output_tokens||0),ctx=loadedCtx();
  let t=`${used.toLocaleString('fr')} tokens`+(ctx?` / ${ctx.toLocaleString('fr')}`:'')+(st.tokens_per_second?` · ${st.tokens_per_second.toFixed(1)} tok/s`:'');
  if(ctx&&used>ctx*.85)t='⚠ Contexte presque plein · '+t;
  return t;
}
async function attach(id){
  detach();
  const me={id,ctrl:new AbortController(),last:Date.now()};live=me;
  generating=true;buttons();
  let msg=null,view=null,frame=0,done=false,err;
  const draw=()=>{frame||=requestAnimationFrame(()=>{frame=0;if(live===me){view.text();scroll()}})};
  try{
    const r=await fetch('/api/chats/'+id+'/stream',{signal:me.ctrl.signal,cache:'no-store'});
    if(!r.ok)throw new Error('Flux indisponible');
    const reader=r.body.pipeThrough(new TextDecoderStream()).getReader();
    let buf='';
    for(;;){
      const {value,done:end}=await reader.read();if(end)break;
      me.last=Date.now();
      const lines=(buf+value).split('\n');buf=lines.pop();
      for(const l of lines){
        if(!l.startsWith('data:'))continue;
        const e=JSON.parse(l.slice(5));
        if(e.type==='snapshot'){
          $('log').querySelector('.live')?.remove();
          msg=e.message;view=bubble(msg,true);scroll(true);
          status(msg.text?'Génération…':msg.reasoning?'Réflexion…':'En attente du modèle…');
        }
        else if(e.type==='reasoning.delta'){view.reason(e.content);status('Réflexion…')}
        else if(e.type==='message.delta'){msg.text+=e.content;draw();status('Génération…')}
        else if(e.type==='prompt_processing.progress')status(`Lecture du message… ${Math.round(e.progress*100)} %`);
        else if(e.type==='model_load.progress')status(`Chargement du modèle… ${Math.round(e.progress*100)} %`);
        else if(e.type==='tool')view.tool(e.tool);
        else if(e.type==='error')err=e.message;
        else if(e.type==='done')done=true;
        if(e.type!=='message.delta')scroll();
      }
    }
  }catch{}
  cancelAnimationFrame(frame);
  if(live!==me)return;
  live=null;
  if(done){await open_(id,err)}
  else{status('Connexion perdue, reprise…');setTimeout(()=>{if(chatId===id&&!live&&!document.hidden)open_(id)},1500)}
}
setInterval(()=>{ // flux silencieux depuis 25 s (les pings arrivent toutes les 10 s) : on le relance
  if(live&&Date.now()-live.last>25000&&!document.hidden)attach(live.id);
},5000);

// Historique côté serveur
function reset(){detach();chatId=null;store.set('chatId',null);generating=false;$('log').replaceChildren();buttons()}
async function open_(id,err){
  try{
    const c=await (await api('/api/chats/'+id)).json();
    if(chatId&&chatId!==id&&live)detach();
    chatId=id;store.set('chatId',id);if(wide.matches)history_().catch(()=>{});
    $('log').replaceChildren();c.messages.forEach(m=>bubble(m));scroll(true);
    if(c.busy){attach(id);return}
    detach();generating=false;buttons();
    const last=c.messages.at(-1);
    status(err||c.error||tokens(last?.role==='assistant'&&last.stats));
  }catch{reset();status(loadedText())}
}
async function history_(){
  const r=await (await api('/api/chats')).json();
  $('list').replaceChildren(...r.chats.map(c=>{
    const row=el('div',{className:'item'}),go=el('button',{textContent:c.title}),del=el('button',{textContent:'🗑'});
    del.setAttribute('aria-label','Supprimer');
    if(c.id===chatId)row.classList.add('current');
    go.onclick=()=>{closeDrawer();detach();open_(c.id)};
    del.onclick=async()=>{
      if(!confirm(`Supprimer « ${c.title} » ?`))return;
      try{await api('/api/chats/delete',{id:c.id});if(c.id===chatId){reset();status(loadedText())}history_()}catch(e){alert(e.message)}
    };
    row.append(go,del);return row;
  }));
}
const wide=matchMedia('(min-width:900px)');
const closeDrawer=()=>{$('drawer').hidden=true;$('backdrop').hidden=true};
$('backdrop').onclick=closeDrawer;
document.addEventListener('keydown',e=>{if(e.key==='Escape')closeDrawer()});
$('newchat').onclick=()=>{reset();status(loadedText());closeDrawer();if(wide.matches)history_().catch(()=>{});$('input').focus()};
$('menu').onclick=()=>{$('drawer').hidden=false;$('backdrop').hidden=false;history_().catch(e=>$('list').textContent=e.message)};
$('close').onclick=closeDrawer;
$('clear').onclick=()=>{reset();status(loadedText())};

async function send(){
  if(generating){api('/api/chat/stop',{id:chatId}).catch(e=>status(e.message));status('Arrêt…');return}
  const text=$('input').value.trim(),m=current(),pics=images;
  if((!text&&!pics.length)||busy)return;
  if(!m||!m.loaded_instances.length){status('Chargez d’abord un modèle');return}
  const id=chatId||[...crypto.getRandomValues(new Uint8Array(12))].map(b=>b.toString(16).padStart(2,'0')).join('');
  chatId=id;store.set('chatId',id);
  bubble({role:'user',text,images:pics});const shown=$('log').lastElementChild;scroll(true);
  $('input').value='';images=[];thumbs();generating=true;buttons();status('Envoi…');
  sending=true;
  try{
    await api('/api/chat',{id,text,images:pics,model:m.loaded_instances[0].id,
      reasoning:$('rwrap').hidden?'':$('reasoning').value,tools:selectedTools()});
  }catch(e){
    shown.remove();$('input').value=text;images=pics;thumbs();generating=false;buttons();status(e.message);
    if(!$('log').children.length){chatId=null;store.set('chatId',null)}
    return;
  }finally{sending=false}
  if(wide.matches)history_().catch(()=>{});
  if(chatId===id)attach(id);
}
$('f').onsubmit=e=>{e.preventDefault();send()};
$('input').onkeydown=e=>{if(e.key==='Enter'&&!e.shiftKey&&matchMedia('(pointer:fine)').matches){e.preventDefault();if(!generating)send()}};
document.addEventListener('visibilitychange',()=>{
  if(document.hidden)return;
  if(!busy)refresh();
  if(live)attach(live.id);       // le téléphone a pu couper le flux en arrière-plan
  else if(chatId&&!sending)open_(chatId);
});
if(wide.matches)history_().catch(()=>{});
(async()=>{loadTools();await refresh();const id=store.get('chatId');if(id)open_(id)})();

$('log').addEventListener('scroll',()=>{const l=$('log');$('down').hidden=l.scrollHeight-l.scrollTop-l.clientHeight<200},{passive:true});
$('down').onclick=()=>scroll(true);
