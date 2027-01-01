'use strict';
async function power(kind,question){
  if(!confirm(question))return;
  try{await api('/api/power/'+kind,{});$('pstate').textContent='Commande envoyée, le PC va perdre la connexion.'}
  catch(e){$('pstate').textContent=e.message}
}
$('psleep').onclick=()=>power('sleep','Mettre le PC en veille ?');
$('poff').onclick=()=>power('shutdown','Éteindre le PC ? Les programmes en cours seront fermés.');
