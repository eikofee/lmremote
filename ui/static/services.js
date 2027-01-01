'use strict';
// Onglets, puis une carte par service (démarrer/arrêter, journal, explorateur de fichiers).
const labels={ready:'● Prêt',running:'● En cours',starting:'◐ Démarrage…',stopped:'○ Arrêté',external:'● Lancé hors de cette application'};
const cards=new Map();

for(const b of document.querySelectorAll('[data-tab]'))b.onclick=()=>{
  for(const o of document.querySelectorAll('[data-tab]')){o.setAttribute('aria-selected',o===b);$(o.dataset.tab).hidden=o!==b}
  document.body.classList.toggle('other',b.dataset.tab!=='chat');
  if(b.dataset.tab==='services')refresh();
};

const enc=p=>p.split('/').map(encodeURIComponent).join('/');
const size=n=>n<1024?n+' o':n<1048576?(n/1024).toFixed(0)+' Ko':n<1073741824?(n/1048576).toFixed(1)+' Mo':(n/1073741824).toFixed(1)+' Go';
const when=t=>new Date(t*1000).toLocaleString('fr',{dateStyle:'short',timeStyle:'short'});
const btn=(text,props)=>el('button',{type:'button',textContent:text,...props});
const post=(url,body)=>api(url,body);

function explorer(svc,folders){
  const st={folder:0,path:''};
  const box=el('div',{className:'files'});
  const crumbs=el('div',{className:'crumbs'}),list=el('div'),err=el('div',{className:'ferr'});
  const sel=el('select',{hidden:folders.length<2});
  folders.forEach((f,i)=>sel.append(el('option',{value:i,textContent:f.name})));
  sel.onchange=()=>{st.folder=+sel.value;st.path='';load()};
  box.append(sel,crumbs,err,list);
  const url=(p,extra='')=>`/files/${encodeURIComponent(svc)}/${st.folder}/${enc(p)}${extra}`;
  const join=(n)=>st.path?st.path+'/'+n:n;

  async function load(){
    err.textContent='';
    try{
      const r=await (await api(`/api/services/${encodeURIComponent(svc)}/files?folder=${st.folder}&path=${encodeURIComponent(st.path)}`)).json();
      st.path=r.path;
      crumbs.replaceChildren();
      const parts=r.path?r.path.split('/'):[];
      crumbs.append(btn(folders[st.folder].name,{onclick:()=>{st.path='';load()}}));
      parts.forEach((p,i)=>{crumbs.append(' / ',btn(p,{onclick:()=>{st.path=parts.slice(0,i+1).join('/');load()}}))});
      list.replaceChildren(...r.entries.map(row));
      if(!r.entries.length)list.textContent='Dossier vide';
    }catch(e){err.textContent=e.message}
  }
  function row(e){
    const path=join(e.name),d=el('div',{className:'f'});
    const img=e.media&&/\.(png|jpe?g|webp|gif)$/i.test(e.name);
    d.append(img?el('img',{className:'thumb',src:url(path),loading:'lazy',alt:''}):el('span',{className:'thumb',textContent:e.dir?'📁':'📄'}));
    const label=[el('span',{textContent:e.name}),el('span',{className:'meta',textContent:(e.dir?'':size(e.size)+' · ')+when(e.mtime)})];
    d.append(e.dir?btn('',{className:'name',onclick:()=>{st.path=path;load()}}):el('a',{className:'name',href:url(path),target:'_blank'}));
    d.querySelector('.name').append(...label);
    if(!e.dir)d.append(el('a',{className:'act',href:url(path,'?dl=1'),textContent:'⬇',title:'Télécharger',download:e.name}));
    if(folders[st.folder].write){
      d.append(btn('✎',{title:'Renommer',onclick:async()=>{
        const to=prompt('Nouveau nom',e.name);if(!to||to===e.name)return;
        try{await post(`/api/services/${encodeURIComponent(svc)}/files/rename`,{folder:st.folder,path,to});load()}catch(x){err.textContent=x.message}}}));
      d.append(btn('🗑',{className:'del',title:'Supprimer',onclick:async()=>{
        if(!confirm(`Supprimer « ${e.name} » ? Cette action est définitive.`))return;
        try{await post(`/api/services/${encodeURIComponent(svc)}/files/delete`,{folder:st.folder,path});load()}catch(x){err.textContent=x.message}}}));
    }
    return d;
  }
  return {box,load};
}

function build(s){
  const c={};
  c.root=el('div',{className:'card'});
  c.state=el('span',{className:'state'});
  c.start=btn('Démarrer',{className:'main',onclick:()=>control(s.id,'start')});
  c.stop=btn('Arrêter',{onclick:()=>control(s.id,'stop')});
  c.link=el('a',{target:'_blank',textContent:'Ouvrir ↗',hidden:true});
  c.msg=el('span',{className:'ferr'});
  c.log=el('pre');
  const logBox=el('details');logBox.append(el('summary',{textContent:'Journal'}),c.log);
  c.root.append(el('div',{className:'row'}),logBox);
  c.root.firstChild.append(el('h3',{textContent:s.name}),c.state);
  const actions=el('div',{className:'row'});actions.append(c.start,c.stop,c.link,c.msg);
  c.root.insertBefore(actions,logBox);
  if(s.folders.length){
    const files=el('details'),ex=explorer(s.id,s.folders);
    files.append(el('summary',{textContent:'Fichiers'}),ex.box);
    files.ontoggle=()=>{if(files.open)ex.load()};
    c.root.append(files);
  }
  return c;
}

async function control(id,op){
  const c=cards.get(id),s=c.data;
  if(op==='start'&&s.confirm&&!confirm(`Lancer ${s.name} ?`))return;
  if(op==='stop'&&!confirm(`Arrêter ${s.name} ? Un travail en cours sera perdu.`))return;
  c.start.disabled=c.stop.disabled=true;c.msg.textContent='';
  try{await post(`/api/services/${encodeURIComponent(id)}/${op}`,{})}catch(e){c.msg.textContent=e.message}
  refresh();
}

async function refresh(){
  if($('services').hidden||document.hidden)return;
  try{
    const r=await (await api('/api/services')).json();
    $('serr').hidden=!r.errors.length;$('serr').textContent=r.errors.join('\n');
    for(const [id,c] of cards)if(!r.services.some(s=>s.id===id)){c.root.remove();cards.delete(id)}
    for(const s of r.services){
      let c=cards.get(s.id);
      if(!c){c=build(s);cards.set(s.id,c);$('cards').append(c.root)}
      c.data=s;
      c.state.textContent=labels[s.state]||s.state;
      c.start.disabled=s.state!=='stopped';
      c.stop.disabled=!['ready','running','starting'].includes(s.state);
      api(`/api/services/${encodeURIComponent(s.id)}/status`).then(x=>x.json()).then(st=>{
        c.log.textContent=st.log;
        c.link.hidden=!(st.link&&['ready','external','running'].includes(s.state));
        if(st.link)c.link.href=st.link;
      }).catch(()=>{});
    }
    $('cards').querySelector('.empty')?.remove();
    if(!r.services.length)$('cards').append(el('p',{className:'empty state',textContent:'Aucun service : ajouter un fichier JSON dans le dossier services/.'}));
  }catch(e){$('serr').hidden=false;$('serr').textContent=e.message}
}
setInterval(refresh,3000);
