'use strict';
const $=id=>document.getElementById(id);
const make=(tag,cls='',text='')=>{const e=document.createElement(tag);e.className=cls;e.textContent=text;return e};
let chats=[], tab='all', current=null, messages=[], more=false, busy=false, timer, draftMap=new Map();
const label=r=>r.kind==='codex'?'Codex '+profileLabel(r.account||'A'):'OpenCode';
// Preserve old favorites for A and OpenCode. A thread ID alone is not unique across profiles.
const chatKey=r=>r.kind==='codex'&&r.account&&r.account!=='A'?r.account+':'+r.id:r.id;
const chatRef=r=>r.kind==='codex'?{kind:r.kind,id:r.id,account:r.account||'A'}:{kind:r.kind,id:r.id};
const PROFILE_SYMBOLS=['★','▲','◆','●','✚','■','☾','✿'];
function profileSymbol(letter){return PROFILE_SYMBOLS[letter?.charCodeAt(0)-65]||'★'}
function profileLabel(letter){return letter?profileSymbol(letter)+' '+letter:''}
let selectedAccount='',accountList=[],accountsLoaded=false,accountError='',accountLoading=null,storedAccount=null,desktopAccount='';
try{storedAccount=localStorage.getItem('ccx-account-v1')}catch{}
if(storedAccount&&storedAccount!=='all')selectedAccount=storedAccount;
function saveAccount(){try{localStorage.setItem('ccx-account-v1',selectedAccount||'all')}catch{}}
function chooseAccount(letter){
  if(letter==='all')letter='';
  if(letter&&(accountsLoaded?!accountList.includes(letter):!/^[A-H]$/.test(letter)))return;
  selectedAccount=letter||'';storedAccount=selectedAccount||'all';saveAccount();drawProfiles();renderList(true);
}
const profilePage=$('profilePage');
function drawProfileBtn(){
  const btn=$('profileBtn'),missing=Boolean(selectedAccount&&accountsLoaded&&!accountList.includes(selectedAccount));
  btn.dataset.account=selectedAccount;btn.dataset.missing=missing?'true':'false';
  btn.replaceChildren(make('b','psym',selectedAccount?profileSymbol(selectedAccount):'✱'),make('span','',selectedAccount?' '+selectedAccount:' Усі'));
  btn.setAttribute('aria-label',(missing?'Профіль Codex '+profileLabel(selectedAccount)+' недоступний. ':selectedAccount?'Профіль Codex: '+profileLabel(selectedAccount)+'. ':'Профіль Codex: усі профілі. ')+'Змінити профіль');
}
function drawProfiles(){
  drawProfileBtn();
  const missing=Boolean(selectedAccount&&accountsLoaded&&!accountList.includes(selectedAccount)),list=$('profileList');
  const rows=accountList.map(a=>{
    const row=make('div','profileRow'),pick=make('button','profilePick');
    pick.type='button';pick.dataset.account=a;pick.setAttribute('aria-pressed',selectedAccount===a);
    pick.append(make('b','psym',profileSymbol(a)),make('span','','Codex '+a));
    pick.onclick=()=>{chooseAccount(a);profilePage.close()};
    const quota=make('button','profileQuota','Квота');
    quota.type='button';quota.setAttribute('aria-label','Квота профілю '+profileLabel(a));
    quota.onclick=()=>showQuota(a);
    row.append(pick,quota);return row;
  });
  if(!accountList.length)list.replaceChildren(make('p','profileEmpty',accountLoading&&!accountsLoaded&&!accountError?'Завантаження профілів…':accountError?'Не вдалося завантажити профілі.':'Немає доступних профілів Codex.'));
  else list.replaceChildren(...rows);
  $('profileAll').setAttribute('aria-pressed',!selectedAccount);
  $('profileMissing').textContent=missing?'Профіль '+profileLabel(selectedAccount)+' більше недоступний. Обери інший профіль.':accountError||'';
  if($('createChat').open)fillCreateAccount();
}
function loadAccounts(){
  if(!accountLoading)accountLoading=fetchAccounts().finally(()=>{accountLoading=null});
  return accountLoading;
}
async function fetchAccounts(){
  try{
    const res=await api('accounts');
    accountList=(Array.isArray(res?.accounts)?res.accounts:[]).filter(a=>/^[A-H]$/.test(a));
    desktopAccount=accountList.includes(res?.selected)?res.selected:accountList[0]||'';
    if(storedAccount===null)selectedAccount=desktopAccount;
    accountsLoaded=true;accountError='';
  }catch(e){accountError=e.message}
  drawProfiles();renderList();
}
async function showQuota(account){
  const box=$('profileQuota');
  box.dataset.for=account;
  box.textContent='Квота '+profileLabel(account)+'…';
  try{
    const res=await api('quota',{account}),windows=Array.isArray(res.windows)?res.windows:[];
    if(box.dataset.for!==account)return;
    const lines=[make('p','quotaPlan',(res.plan?res.plan+' · ':'')+profileLabel(account))];
    for(const w of windows){
      const used=Number(w.used),left=Number.isFinite(used)?Math.max(0,Math.min(100,Math.round(100-used))):null;
      const reset=typeof w.reset==='number'?stamp.format(w.reset):w.reset;
      lines.push(make('p','',(w.label||'Вікно')+': '+(left==null?'—':'залишилось '+left+'%')+(reset?' · до '+reset:'')));
    }
    if(!windows.length)lines.push(make('p','','Даних про квоти немає.'));
    box.replaceChildren(...lines);
  }catch(e){if(box.dataset.for===account)box.replaceChildren(make('p','quotaError',e.message))}
}
$('profileBtn').onclick=()=>{$('profileQuota').replaceChildren();profilePage.showModal();loadAccounts();drawProfiles()};
$('closeProfile').onclick=()=>profilePage.close();
$('profileAll').onclick=()=>{chooseAccount('');profilePage.close()};
profilePage.onclick=e=>{if(e.target===profilePage&&e.clientY<profilePage.getBoundingClientRect().top)profilePage.close()};
function fillCreateAccount(){
  const codex=$('createKind').value==='codex',sel=$('createAccount');
  $('createAccountRow').hidden=!codex;
  if(!codex)return;
  const desired=sel.dataset.choice||selectedAccount||desktopAccount;
  if(sel.options.length!==accountList.length||[...sel.options].some((o,i)=>o.value!==accountList[i]))
    sel.replaceChildren(...accountList.map(a=>new Option(profileLabel(a),a)));
  sel.value=accountList.includes(desired)?desired:'';
  $('submitCreate').disabled=creating||!first.value.trim()||!sel.value;
  if(!sel.value&&accountsLoaded)$('createHint').textContent='Вибери доступний профіль Codex.';

}
function notice(text){
  $('notice').textContent=text;$('notice').hidden=false;
  clearTimeout(timer);timer=setTimeout(()=>$('notice').hidden=true,4500);
}
let chatVersion='',messageVersion='';
async function api(route,body={},version=''){
  const ac=new AbortController(), t=setTimeout(()=>ac.abort(),route==='copy'?45000:30000);
  try{
    const r=await fetch('/api/'+route,{method:'POST',headers:{'Content-Type':'application/json','X-CCX-Version':version},body:JSON.stringify(body),signal:ac.signal});
    const stamp=Number(r.headers.get('X-CCX-Time'));if(stamp)skew=stamp-Date.now();
    if(r.status===403)throw Error('Цей пристрій не має доступу до CCX.');
    if(r.status===204)return null;
    const result=await r.json();
    if(r.ok){
      const hash=r.headers.get('X-CCX-Version')||'';
      if(route==='chats')chatVersion=hash;
      if(route==='messages'||route==='work')result.version=hash;
    }
    if(!r.ok)throw Error(result.message||'Перевір підключення та стан чату на ПК.');
    return result;
  }catch(e){
    if(e.name==='AbortError'||e instanceof TypeError)throw Error('Немає зв’язку з ПК. Перевір Tailscale.');
    throw e;
  }finally{clearTimeout(t)}
}
const root=document.documentElement, reduce=matchMedia('(prefers-reduced-motion: reduce)');
const shelf=$('shelf'),list=$('list'),feed=$('feed');
const settings={themes:'dusk',sizes:'normal',motion:true,stars:[]};
try{Object.assign(settings,JSON.parse(localStorage.getItem('ccx-view-v1')||'{}'))}catch{}
const stars=new Set(Array.isArray(settings.stars)?settings.stars:[]);
const provider={opencode:'oc',codex:'cx'};
let favorites=false,filtered=[],windowStart=-1,windowEnd=-1,rowHeight=80,scrollFrame=0;
const icon=(name,cls='')=>{
  const ns='http://www.w3.org/2000/svg';
  const svg=document.createElementNS(ns,'svg'),use=document.createElementNS(ns,'use');
  svg.setAttribute('aria-hidden','true');
  if(cls)svg.setAttribute('class',cls);
  use.setAttribute('href','#'+name);svg.append(use);return svg;
};
function save(){
  settings.stars=[...stars];
  try{localStorage.setItem('ccx-view-v1',JSON.stringify(settings))}
  catch{notice('Налаштування діятимуть до закриття сторінки.')}
}
function prefs(){
  for(const key of ['themes','sizes']){
    const nodes=[...$(key).children];
    if(!nodes.some(b=>b.dataset.value===settings[key]))settings[key]=nodes[0].dataset.value;
    nodes.forEach(b=>b.setAttribute('aria-pressed',b.dataset.value===settings[key]));
  }
  root.dataset.sky=settings.themes;root.dataset.size=settings.sizes;
  document.querySelector('meta[name=theme-color]').content={dusk:'#100e2c',frost:'#080f2b',ember:'#180f29'}[settings.themes];
  root.classList.toggle('quiet',!settings.motion||reduce.matches);
  $('motion').setAttribute('aria-checked',Boolean(settings.motion&&!reduce.matches));
  $('motion').disabled=reduce.matches;
  $('motionHint').textContent=reduce.matches?'Вимкнено в налаштуваннях пристрою':'Небо, переходи та індикатори';
}
for(const key of ['themes','sizes']){
  for(const b of $(key).children)b.onclick=()=>{
    const atEnd=feed.scrollHeight-feed.scrollTop-feed.clientHeight<64;
    settings[key]=b.dataset.value;prefs();save();
    if(current&&atEnd)feed.scrollTop=feed.scrollHeight;
  }
}
$('motion').onclick=()=>{settings.motion=!settings.motion;prefs();save()};
reduce.addEventListener('change',prefs);
for(const b of document.querySelectorAll('.options'))b.onclick=()=>{
  $('prefs').showModal();root.classList.add('paused');
};
$('prefs').onclick=e=>{
  if(e.target===$('prefs')&&e.clientY<$('prefs').getBoundingClientRect().top)$('prefs').close()
};
$('close').onclick=()=>$('prefs').close();
$('prefs').onclose=()=>root.classList.toggle('paused',document.hidden);
function tile(node,id){
  let h=0;
  for(let i=0;i<id.length;i++)h=(Math.imul(31,h)+id.charCodeAt(i))|0;
  const k=Math.abs(h)%16;
  node.style.backgroundPosition=(k%4*100/3)+'% '+(Math.floor(k/4)*100/3)+'%';
}
function pinState(button,row){
  const active=stars.has(chatKey(row));
  button.setAttribute('aria-pressed',active);
  button.setAttribute('aria-label',(active?'Вилучити з обраного. ':'Додати до обраного. ')+row.title);
}
// Server time is used for elapsed durations even if the phone clock is skewed.
let skew=0, clockHandle=0;
const foldState=new Map();
function elapsed(ms){
  const s=Math.max(0,Math.floor(ms/1000));
  const two=n=>String(n).padStart(2,'0');
  return (s>=3600?Math.floor(s/3600)+':':'')+two(Math.floor(s/60)%60)+':'+two(s%60);
}
function now(){return Date.now()+skew}
function runClock(){
  clearTimeout(clockHandle);
  if(document.hidden)return;
  let ticking=false;
  if(!current){
    for(const el of list.querySelectorAll('time[data-start]')){
      el.textContent=elapsed(now()-Number(el.dataset.start));ticking=true;
    }
  }else if(current.run?.live){
    const run=current.run;
    if(run.start)$('duration').textContent=elapsed(now()-run.start);
    const lag=now()-run.last;
    $('lag').textContent=lag>=20000?'Без змін '+elapsed(lag):'';
    ticking=true;
  }
  if(ticking)clockHandle=setTimeout(runClock,1000);
}
const phases={
  starting:'Працює · підготовка',reasoning:'Працює · міркує',text:'Пише відповідь',
  tool:'Виконує інструмент',retry:'Повторює запит',compact:'Стискає контекст',
  next:'Працює · наступний крок',background:'Фонова задача',queued:'У черзі',
  permission:'Потрібен дозвіл на ПК',form:'Чекає на відповідь на ПК',
  offline:'OpenCode недоступний',paused:'Сесію призупинено',
  interrupted:'Зупинено',failed:'Помилка OpenCode',succeeded:'Готово',idle:'Очікує повідомлення'
};
function workerCount(n){
  $('workerCount').hidden=!n;
  $('workerCount').textContent=n||'';
}
function updateRun(res){
  workerCount(res.workers);
  const run=res.run;
  current.run=run;
  current.status=res.status;
  current.interruptId=res.interruptId||null;
  composeState();
  const state=$('status');
  state.dataset.state=res.status;
  $('thinking').hidden=res.status!=='busy'||['permission','form'].includes(run?.phase);
  if(!run){
    state.textContent=res.status==='busy'?'Працює…':res.status==='open'?'Відкрито на ПК':'Підключено через Tailscale';
  }else{
    let label=phases[run.phase]||'Очікує повідомлення';
    if(run.phase==='tool'&&run.tool)label='Працює · '+run.tool;
    if(run.phase==='offline'||run.phase==='failed')state.dataset.state='offline';
    if(['permission','form','paused','queued'].includes(run.phase))state.dataset.state='waiting';
    const duration=make('time','duration');duration.id='duration';
    if(!run.live&&run.start&&run.end>=run.start&&['succeeded','failed','interrupted'].includes(run.phase)){
      duration.textContent=elapsed(run.end-run.start);
    }
    const lag=make('small','lag');lag.id='lag';
    state.replaceChildren(make('span','phase',label),lag,duration);
  }
  const q=$('queued'),items=res.queue||[];
  q.hidden=!items.length;
  if(items.length){
    const summary=make('summary','', 'У черзі · '+items.length+'  —  '+items[0].text.slice(0,60));
    q.replaceChildren(summary,...items.map(m=>make('div','',m.text)));
  }else{q.replaceChildren();q.open=false}
  runClock();
}
function showSteps(m){
  const box=make('details','steps');
  const summary=make('summary'),tools=m.tools||[];
  const title=m.reason?'Міркування DeepSeek':m.phase==='retry'?'Повтор запиту':
    tools.length?'Інструменти':m.phase==='reasoning'?'Міркує…':'Очікування відповіді';
  const heading=make('span','step-name',title);
  summary.append(icon('pulse'),heading);
  if(tools.length)summary.append(make('span','tool-name',tools.length===1?tools[0].name:'×'+tools.length));
  if(m.completed)summary.append(make('time','',elapsed(m.completed-m.ts*1000)));
  box.append(summary);
  const body=make('div','step-body');
  if(m.reason)body.append(make('div','reason',m.reason));
  if(!m.reason&&!tools.length)body.append(make('div','reason',m.phase==='retry'?'OpenCode повторить запит.':'Текст кроку ще не отримано.'));
  for(const tool of tools){
    const names={completed:'Виконано',running:'Виконується',streaming:'Підготовка',error:'Помилка',failed:'Помилка'};
    const line=make('div','tool-line');
    line.append(make('span','',tool.name),make('span','',names[tool.state]||'Інструмент'));
    body.append(line);
  }
  box.append(body);
  box.open=foldState.get(m.seq)??Boolean(m.reason?.trim());
  summary.onclick=()=>foldState.set(m.seq,!box.open);
  return box;
}

function createRow(row,index){
  const item=make('div','item'),b=make('button','row'),info=make('span','grow');
  const art=make('span','tile'),desc=make('span','desc'),pin=make('button','pin');
  item.setAttribute('role','listitem');
  item.dataset.index=index;
  item.style.top=index*rowHeight+'px';
  item.setAttribute('aria-setsize',filtered.length);
  item.setAttribute('aria-posinset',index+1);
  tile(art,row.id);
  art.setAttribute('aria-hidden','true');
  if(row.status)art.append(make('i',row.status));
  const name=row.model&&row.model!=='—'?row.model:label(row);
  const folder=row.folder==='/'?'/':row.folder.split('/').filter(Boolean).pop();
  const status=row.status==='busy'?', працює':row.status==='open'?', відкрито на ПК':'';
  b.setAttribute('aria-label',[row.title,label(row),name,row.folder].join(', ')+status);
  b.title=b.getAttribute('aria-label');
  if(row.kind==='codex'){
    const mark=make('span','profileMark');mark.dataset.account=row.account||'A';
    mark.append(make('b','psym',profileLabel(mark.dataset.account)));desc.append(mark);
  }
  desc.append(icon(provider[row.kind]),make('span','model',name));
  if(folder)desc.append(make('span','sep','·'),make('span','folder',folder));
  info.append(make('span','title',row.title),desc);desc.classList.add(row.kind);
  const when=make('time','',chatTime(row.updated));
  if(row.status==='busy'){
    when.className='working';when.textContent=row.started?elapsed(now()-row.started):'Працює';
    if(row.started)when.dataset.start=row.started;
    if(folder)desc.lastChild.remove();else desc.append(make('span','sep','·'));
    desc.append(make('span','working',row.workers?'Субагенти · '+row.workers:'Працює'));
  }
  b.append(art,info,when);
  b.onclick=()=>openChat(row);
  pin.append(icon('star','fav'));pinState(pin,row);
  pin.onclick=()=>{
    if(stars.has(chatKey(row)))stars.delete(chatKey(row));else stars.add(chatKey(row));
    pinState(pin,row);save();
    if(stars.has(chatKey(row))){pin.classList.add("pop");setTimeout(()=>pin.classList.remove("pop"),350)}
    if(favorites)renderList();
  };
  item.append(b,pin);return item;
}
function positionRows(force=false){
  if(current)return;
  const y=shelf.scrollTop,heroHeight=$('hero').offsetHeight;
  const safe=parseFloat(getComputedStyle($('hero')).paddingTop)||0;
  document.querySelector('.controls').classList.toggle('stuck',y>=heroHeight-safe-1);
  if(!filtered.length)return;
  const {start,end}=rowWindow(filtered.length,Math.max(0,y-heroHeight+safe),shelf.clientHeight,rowHeight,6);
  if(!force&&start===windowStart&&end===windowEnd)return;
  if(force||end<=windowStart||start>=windowEnd){
    const frag=document.createDocumentFragment();
    for(let i=start;i<end;i++)frag.append(createRow(filtered[i],i));
    list.replaceChildren(frag);
  }else{
    while(list.firstChild&&Number(list.firstChild.dataset.index)<start)list.firstChild.remove();
    while(list.lastChild&&Number(list.lastChild.dataset.index)>=end)list.lastChild.remove();
    for(let i=windowStart-1;i>=start;i--)list.prepend(createRow(filtered[i],i));
    for(let i=windowEnd;i<end;i++)list.append(createRow(filtered[i],i));
  }
  windowStart=start;windowEnd=end;runClock();
}
function scheduleRows(){
  if(!scrollFrame)scrollFrame=requestAnimationFrame(()=>{scrollFrame=0;positionRows()});
}
shelf.addEventListener('scroll',scheduleRows,{passive:true});
window.addEventListener('resize',scheduleRows);
function renderList(reset=false){
  const q=$('search').value.trim().toLowerCase();
  filtered=chats.filter(r=>(tab==='all'||tab===r.kind||(tab==='active'&&r.status))&&
    (r.kind!=='codex'||!selectedAccount||r.account==null||r.account===selectedAccount)&&
    (!favorites||stars.has(chatKey(r)))&&(!q||r.match.includes(q)));
  if(current)return;
  const hero=$('hero').offsetHeight;
  if(reset)shelf.scrollTop=Math.min(shelf.scrollTop,hero);
  $('total').textContent=filtered.length;
  list.style.height=filtered.length?filtered.length*rowHeight+'px':'auto';
  if(!filtered.length){
    const empty=make('div','empty'),pic=make('div','tile'),resetButton=make('button','','Показати всі розмови');
    tile(pic,'7');empty.append(pic,document.createTextNode(favorites&&!stars.size?'Торкнися зірки біля розмови, щоб зберегти її тут.':'Розмов не знайдено'));
    resetButton.onclick=()=>{if(selectedAccount)chooseAccount('');$('search').value='';favorites=false;$('saved').setAttribute('aria-pressed','false');selectTab('all')};
    empty.append(resetButton);list.replaceChildren(empty);
  }
  positionRows(true);
}
let loading=false;
function spin(id){
  const el=$(id);el.classList.add('spin');setTimeout(()=>el.classList.remove('spin'),600);
}
async function refresh(force=false){
  if(loading)return;
  loading=true;
  try{
    const rows=await api('chats',{profiles:true},force?'':chatVersion);
    $('online').textContent='Tailscale';$('online').dataset.state='online';
    if(!rows)return;
    chats=rows;
    for(const r of chats)r.match=[r.title,r.model,r.folder,label(r)].join(' ').toLowerCase();
    renderList();
  }catch(e){
    $('online').textContent='Офлайн';$('online').dataset.state='offline';
    if(!chats.length)list.replaceChildren(make('div','empty',e.message));
    if(force)notice(e.message);
  }finally{loading=false}
}
function selectTab(name){
  tab=name;
  for(const b of document.querySelectorAll('nav button')){
    b.classList.toggle('on',b.dataset.tab===tab);b.setAttribute('aria-pressed',b.dataset.tab===tab);
  }
  renderList(true);
}
$('saved').onclick=()=>{
  favorites=!favorites;$('saved').setAttribute('aria-pressed',favorites);renderList(true);
};
for(const b of document.querySelectorAll('nav button'))b.onclick=()=>selectTab(b.dataset.tab);
$('reload').onclick=()=>{spin('reload');refresh(true)};
$('search').oninput=()=>renderList(true);
$('search').onkeydown=e=>{if(e.key==='Enter')e.target.blur()};
$('search').onfocus=()=>{if(window.innerHeight<600)shelf.scrollTop=$('hero').offsetHeight};
function nonce(){
  return [...crypto.getRandomValues(new Uint8Array(16))].map(n=>n.toString(16).padStart(2,'0')).join('');
}
const createDialog=$('createChat'),first=$('firstMessage');
let creating=false,createNonce='';
function createReady(){
  $('submitCreate').disabled=creating||!first.value.trim();
  $('createHint').textContent=$('createKind').value==='opencode'?'DeepSeek V4.1 Flash':'Модель із налаштувань Codex на ПК';
  fillCreateAccount();
}
$('newChat').onclick=()=>{
  $('search').blur();loadAccounts();
  const folders=new Set(['~']);
  for(const r of chats)if(!r.missing&&r.folder&&/^(~\/|\/)/.test(r.folder))folders.add(r.folder);
  const last=$('createFolder').value;
  $('createFolder').replaceChildren(...[...folders].map(f=>new Option(f==='~'?'Домашня папка (~)':f,f)));
  if(!first.value){
    $('createAccount').dataset.choice='';createNonce='';$('createError').textContent='';
    $('createKind').value=tab==='codex'?'codex':'opencode';
  }else if(folders.has(last))$('createFolder').value=last;
  else createNonce='';
  createReady();
  createDialog.showModal();
};
$('createForm').oninput=e=>{
  if(e.target===$('createAccount'))e.target.dataset.choice=e.target.value;
  createNonce='';$('createError').textContent='';createReady();
};
$('cancelCreate').onclick=()=>createDialog.close();
createDialog.oncancel=e=>{if(creating)e.preventDefault()};
createDialog.onclick=e=>{
  if(!creating&&e.target===createDialog&&e.clientY<createDialog.getBoundingClientRect().top)createDialog.close();
};
$('createForm').onsubmit=async e=>{
  e.preventDefault();
  if(creating||!first.value.trim())return;
  const kind=$('createKind').value,folder=$('createFolder').value,text=first.value;
  const account=kind==='codex'?$('createAccount').value:'';
  if(kind==='codex'&&!account){$('createError').textContent='Немає доступного профілю Codex. Відкрий список профілів і онови його.';return}
  creating=true;
  if(!createNonce)createNonce=nonce();
  $('createError').textContent='';
  $('submitLabel').textContent='Створюю…';
  for(const el of e.target.elements)el.disabled=true;
  try{
    const request={kind,folder,text,nonce:createNonce};
    if(kind==='codex')request.account=account;
    const row=await api('create',request);
    row.match=[row.title,row.model,row.folder,label(row)].join(' ').toLowerCase();
    chats=[row,...chats.filter(r=>chatKey(r)!==chatKey(row)||r.kind!==row.kind)];
    chatVersion='';first.value='';createNonce='';
    createDialog.close();
    if(account&&selectedAccount&&account!==selectedAccount)chooseAccount(account);
    $('search').value='';favorites=false;$('saved').setAttribute('aria-pressed','false');
    selectTab(tab===kind?kind:'all');shelf.scrollTop=0;
    openChat(row);
  }catch(err){
    $('createError').textContent=err.message+' Перевір список чатів перед повтором.';
  }finally{
    creating=false;
    for(const el of e.target.elements)el.disabled=false;
    $('submitLabel').textContent='Створити й надіслати';createReady();
  }
};
let markdown;
function loadMarkdown(){
  if(!markdown)markdown=new Promise(resolve=>{
    const s=make('script');s.src='/markdown.js';
    s.onload=()=>resolve(true);
    s.onerror=()=>{markdown=null;resolve(false)};
    document.head.append(s);
  });
  return markdown;
}
const stamp=new Intl.DateTimeFormat('uk-UA',{day:'2-digit',month:'short',hour:'2-digit',minute:'2-digit'});
let shown=12;
function replyBelow(){
  if(current?.kind!=='opencode')return false;
  const header=$('messages').lastElementChild?.querySelector('.assistant > header');
  return header&&header.getBoundingClientRect().top>=feed.getBoundingClientRect().bottom-60;
}
function showTip(){
  const button=$('latest');
  button.hidden=feed.scrollHeight-feed.clientHeight-feed.scrollTop<180;
  button.classList.toggle('reply',!button.hidden&&Boolean(replyBelow()));
}
function goLatest(start=false){
  feed.scrollTop=feed.scrollHeight;
  if(start&&current?.kind==='opencode'){
    const newest=$('messages').lastElementChild;
    const anchor=newest?.querySelector('header')||newest?.querySelector('.steps[open]');
    if(anchor){
      const gap=anchor.getBoundingClientRect().top-feed.getBoundingClientRect().top-8;
      if(gap<0)feed.scrollTop+=gap;
    }
  }
  showTip();
}
feed.addEventListener('scroll',showTip,{passive:true});
$('latest').onclick=()=>goLatest(replyBelow());
function renderMessages(mode){
  const prev=feed.scrollHeight,y=feed.scrollTop,stick=prev-y-feed.clientHeight<100;
  const container=$('messages'),active=messages.slice(-shown);
  const last=active.at(-1),oldLast=container.lastElementChild;
  const freshText=last?.role==='assistant'&&last.text?.trim()&&
    (oldLast?.dataset.seq!==String(last.seq)||!oldLast?.rawText?.trim());
  const existing=new Map([...container.children].map(node=>[node.dataset.seq,node]));
  if(!active.length)container.replaceChildren(make('div','empty',current.status==='busy'?'Чекаю на перше повідомлення…':'Поки немає текстових повідомлень'));
  for(const m of active){
    const seq=String(m.seq),prevNode=existing.get(seq);
    existing.delete(seq);
    const revision=[m.updated,m.completed,m.phase,m.tools?.map(t=>t.name+":"+t.state)].join('|');
    if(prevNode&&prevNode.rawText===m.text&&prevNode.rawReason===m.reason&&prevNode.revision===revision)continue;
    const user=m.role==='user',block=make('div','msg '+m.role),h=make('header');
    if(!user)h.append(icon(provider[current.kind],current.kind));
    h.append(make('span','',user?'Ти':label(current)),make('time','',stamp.format(m.ts*1000)));
    block.rawText=m.text;block.rawReason=m.reason;block.dataset.seq=seq;
    block.revision=revision;
    if(m.failed)block.classList.add('failed');
    const intermediate=!user&&!m.text&&(m.phase||m.tools?.length||m.reason);
    if(intermediate)block.classList.add('intermediate');
    if(!user&&(m.reason||m.tools?.length||intermediate)){
      block.append(showSteps(m));
    }
    if(!intermediate)block.append(h);
    if(m.text){
      const body=content(m.text);
      const copy=make('button','copy-msg');copy.append(icon('copy'));copy.setAttribute('aria-label','Копіювати повідомлення');
      copy.onclick=()=>copyText(m.text,body);h.append(copy);
      block.append(body);
    }
    if(!prevNode&&mode!=='open'&&mode!=='older')block.classList.add('arrived');

    if(prevNode)prevNode.replaceWith(block);
    else if(mode==='older'&&existing.size)container.insertBefore(block,existing.values().next().value);
    else container.append(block);
  }
  for(const old of existing.values())old.remove();
  $('older').hidden=!more&&messages.length<=shown;
  $('awaiting').hidden=!(current.dialog&&current.run?.live&&last?.role==='user');
  if(mode==='older')feed.scrollTop=y+feed.scrollHeight-prev;
  else if(stick||mode==='open'||mode==='send')return goLatest(mode==='open'||freshText);
  showTip();
}
let tick=0,pending=false;
async function sync(mode='auto'){
  if(!current||pending&&(mode==='auto'||mode==='older'))return;
  const target=current,id=++tick;pending=true;
  const query={...chatRef(target),dialog:!!target.dialog};
  if(mode==='auto'&&target.kind==='opencode'&&messages.length)query.since=messages.at(-1).seq;
  if(mode==='older'){
    if(messages.length>shown){shown=Math.min(shown+12,messages.length);renderMessages(mode);pending=false;return}
    if(!messages.length||!more){pending=false;return}
    query.before=messages[0].seq;
  }
  try{
    const [res]=await Promise.all([api('messages',query,mode==='auto'?messageVersion:''),loadMarkdown()]);
    if(id!==tick||target!==current||!res)return;
    if(mode!=='older')messageVersion=res.version||'';
    if(mode!=='older')updateRun(res);
    const start=res.messages[0]?.seq;
    let next=res.messages;
    if(mode==='older'){next=next.concat(messages);more=res.more;shown+=Math.min(12,res.messages.length)}
    else if(res.incremental&&start===undefined){return}
    else if(res.reset||mode==='open'||start===undefined||!messages.length||start>messages.at(-1).seq)more=res.more;
    else{
      next=messages.filter(m=>m.seq<start).concat(next);
      if(next.length>messages.length){
        shown+=next.length-messages.length;
        if(shown>48&&feed.scrollHeight-feed.clientHeight-feed.scrollTop<100){
          shown=36;next=next.slice(-48);more=true;
        }
      }
    }
    messages=next;
    renderMessages(mode);
  }catch(e){
    if(current===target&&id===tick){current.run=null;clearTimeout(clockHandle);$('thinking').hidden=true;messageVersion='';$('status').dataset.state='offline';$('status').textContent=e.message;if(mode!=='auto')notice(e.message)}
  }finally{if(id===tick)pending=false}
}
function resize(){
  const d=$('draft');d.style.height='auto';d.style.height=Math.min(145,d.scrollHeight)+'px';
}
let savedY=0;
function selectView(dialog){
  current.dialog=dialog;$('awaiting').hidden=true;
  [...$('ocView').children].forEach((btn,i)=>btn.setAttribute('aria-pressed',Boolean(i)===dialog));
  messages=[];shown=12;more=false;messageVersion='';
  $('messages').replaceChildren();$('older').hidden=true;
}
$('awaiting').onclick=()=>$('ocView').firstElementChild.click();
[...$('ocView').children].forEach((btn,i)=>btn.onclick=()=>{
  if(!current||current.dialog===Boolean(i))return;
  selectView(Boolean(i));sync('open');
});
function openChat(row,push=true){
  $('search').blur();savedY=shelf.scrollTop;
  foldState.clear();$('queued').hidden=true;$('queued').open=false;
  messageVersion='';current={...row};messages=[];shown=12;more=false;
  workerCount(row.workers);$('ocView').hidden=row.kind!=='opencode';selectView(false);
  const flip=$('switchChat');
  flip.hidden=row.kind!=='codex';
  flip.dataset.account=row.account||'A';
  flip.replaceChildren(make('b','psym',profileLabel(flip.dataset.account)),make('span','','⇄'));
  flip.setAttribute('aria-label','Продовжити чат Codex '+flip.dataset.account+' в іншому профілі');
  tile($('portrait'),row.id);$('title').textContent=row.title;
  $('subtitle').textContent=[label(row),row.model].filter(Boolean).join(' · ');
  $('thinking').hidden=true;$('latest').hidden=true;
  $('status').textContent='Підключення…';$('messages').replaceChildren();$('older').hidden=true;
  $('inbox').hidden=true;$('thread').hidden=false;
  $('draft').value=draftMap.get(chatKey(row))||'';resize();composeState();
  if(push)history.pushState({chat:chatKey(row)},'','#chat');
  sync('open');clearTimeout(pollTimer);pollTimer=setTimeout(poll,row.kind==='opencode'?1600:4000);
}
const transferPage=$('transferPage');
let transferring=false,transferNonce='';
$('switchChat').onclick=async()=>{
  const source=current;
  if(!source||source.kind!=='codex')return;
  transferNonce='';
  const sel=$('transferAccount');
  $('transferError').textContent='';sel.replaceChildren();
  $('transferSubmit').disabled=true;
  transferPage.showModal();
  await loadAccounts();
  if(current!==source||!transferPage.open)return;
  const others=accountList.filter(a=>a!==source.account);
  sel.replaceChildren(...others.map(a=>new Option('Codex '+profileLabel(a),a)));
  if(others.includes(selectedAccount))sel.value=selectedAccount;
  const error=accountError||(!accountList.includes(source.account)?'Профіль цього чату недоступний.':!others.length?'Додай ще один профіль Codex на ПК.':source.status==='busy'?'Спочатку зупини запит або дочекайся відповіді.':'');
  $('transferError').textContent=error;
  $('transferSubmit').disabled=Boolean(error);
};
$('transferAccount').onchange=()=>{transferNonce=''};
$('closeTransfer').onclick=()=>transferPage.close();
transferPage.oncancel=e=>{if(transferring)e.preventDefault()};
$('transferSubmit').onclick=async()=>{
  const source=current,target=$('transferAccount').value;
  if(transferring||!source||!target||target===source.account)return;
  transferring=true;
  if(!transferNonce)transferNonce=nonce();
  for(const el of transferPage.querySelectorAll('select,button'))el.disabled=true;
  $('transferError').textContent='Створюю копію…';
  try{
    const row=await api('copy',{...chatRef(source),target,nonce:transferNonce});
    if(current!==source)return;
    draftMap.set(chatKey(source),$('draft').value);
    row.match=[row.title,row.model,row.folder,label(row)].join(' ').toLowerCase();
    chats=[row,...chats.filter(r=>chatKey(r)!==chatKey(row))];chatVersion='';
    transferPage.close();
    chooseAccount(target);
    $('search').value='';favorites=false;$('saved').setAttribute('aria-pressed','false');selectTab('codex');
    history.replaceState({chat:chatKey(row)},'','#chat');
    openChat(row,false);
    notice(row.clipped?'Скопійовано останню частину історії':'Контекст скопійовано. Напиши наступне повідомлення.');
  }catch(e){$('transferError').textContent=e.message}
  finally{
    transferring=false;
    for(const el of transferPage.querySelectorAll('select,button'))el.disabled=false;
  }
};

function closeChat(){
  if(current)draftMap.set(chatKey(current),$('draft').value);
  current=null;tick++;pending=false;$('thread').hidden=true;$('inbox').hidden=false;
  $('messages').replaceChildren();messages=[];shelf.scrollTop=savedY;
  renderList();refresh();clearTimeout(pollTimer);pollTimer=setTimeout(poll,10000);
}
$('back').onclick=()=>history.back();
window.onpopstate=e=>{
  if(transferPage.open){if(!transferring)transferPage.close();history.pushState({chat:chatKey(current)},'','#chat');return}
  if(workPage.open){workPage.close();history.pushState({chat:chatKey(current)},'','#chat');return}
  const row=chats.find(r=>chatKey(r)===e.state?.chat);
  if(row)openChat(row,false);else closeChat();
};
$('older').onclick=()=>sync('older');
$('sync').onclick=()=>{spin('sync');sync('refresh')};
function composeState(){
  const running=Boolean(current?.interruptId),writing=Boolean($('draft').value.trim());
  $('sendNow').hidden=running;
  $('stopTurn').hidden=!running;
  $('turnActions').hidden=!running||!writing;
  $('queueTurn').hidden=current?.kind!=='opencode';
  for(const id of ['sendNow','stopTurn','replaceTurn','queueTurn'])$(id).disabled=busy;
}
$('draft').oninput=()=>{resize();composeState()};
$('send').onsubmit=e=>{
  e.preventDefault();
  deliver(current?.interruptId?'replace':'send');
};
$('stopTurn').onclick=()=>deliver('stop');
$('replaceTurn').onclick=()=>deliver('replace');
$('queueTurn').onclick=()=>deliver('send');
async function deliver(action){
  const target=current,stop=action==='stop',interrupt=action!=='send';
  const text=stop?null:$('draft').value;
  if(busy||!target||(!stop&&!text.trim())||(interrupt&&!target.interruptId))return;
  const request={...chatRef(target),nonce:nonce()};
  if(!stop)request.text=text;
  if(interrupt)request.expected=target.interruptId;
  busy=true;composeState();
  try{
    const result=await api(interrupt?'interrupt':'send',request);
    if(current===target){
      if(!stop&&$('draft').value===text){$('draft').value='';resize()}
      await sync(stop?'refresh':'send');
      if(current===target){
        if(stop)notice(result.interrupted?'Зупинено':'Виконання вже завершено');
        else if(interrupt)notice(result.interrupted?'Перервано · новий запит надіслано':'Новий запит надіслано');
        else notice(!$('queued').hidden?'Повідомлення в черзі OpenCode':'Передано в '+label(target));
        clearTimeout(pollTimer);pollTimer=setTimeout(poll,900);
      }
    }
    if(!stop&&draftMap.get(chatKey(target))===text)draftMap.delete(chatKey(target));
  }catch(err){
    if(current===target){
      notice(err.message+' Перед повтором перевір чат.');
      messageVersion='';sync('refresh');
    }
  }finally{busy=false;composeState()}
}
const workPage=$('workPage');
const workLabels={live:'Працює',done:'Готово',failed:'Помилка',idle:'Неактивний',stopped:'Зупинено'};
let work=null,workTimer,workClock;
function workTime(item){
  const t=make('time');
  if(item.start&&item.status==='live'){
    t.dataset.since=item.start;t.textContent=elapsed(now()-item.start);
  }else if(item.start&&item.end>=item.start)t.textContent=elapsed(item.end-item.start);
  return t;
}
function workStatus(item){
  return make('span','workState '+item.status,workLabels[item.status]||workLabels.idle);
}
function drawWork(w){
  const {agents,commands,more}=w.data;
  const live=agents.filter(a=>a.status==='live').length;
  workerCount(live);$('agentTotal').textContent=agents.length;
  $('agentLive').textContent=live?'Активні · '+live:'';
  const names=new Map(agents.map(a=>[a.id,a.name]));
  names.set(w.id,'Основний чат');
  const subset=w.expanded?agents:agents.slice(0,Math.max(3,live));
  const cards=subset.map(a=>{
    const card=make('button','agentCard'),art=make('span','tile'),info=make('span','grow');
    tile(art,a.id);
    const title=make('span','agentName'),meta=make('span','agentMeta');
    title.append(make('strong','',a.name),workStatus(a));
    meta.append(make('span','',[a.role,a.model].filter(Boolean).join(' · ')||'Субагент'),workTime(a));
    info.append(title,meta);card.append(art,info);
    card.setAttribute('aria-pressed',w.owner===a.id);
    card.onclick=()=>filterWork(w.owner===a.id?'':a.id);
    return card;
  });
  $('agents').replaceChildren(...(cards.length?cards:[make('div','workEmpty','У цьому чаті ще немає субагентів.')]));
  $('allAgents').hidden=agents.length<=Math.max(3,live);
  $('allAgents').textContent=w.expanded?'Згорнути':'Показати всіх · '+agents.length;
  $('workFilter').textContent=names.get(w.owner)||'';
  $('allCalls').setAttribute('aria-pressed',!w.owner);
  $('mainCalls').setAttribute('aria-pressed',w.owner===w.id);
  const calls=commands.map(c=>{
    const row=make('div','call'),head=make('div','callHead');
    const t=make('time','',c.start?stamp.format(c.start):'');
    head.append(make('b','',c.tool),workStatus(c),t);
    const exit=c.exit==null?'':' · код '+c.exit;
    row.append(head,make('div','callOwner',(names.get(c.owner)||'Субагент')+exit));
    if(c.status==='live'&&c.start)t.replaceWith(workTime(c));
    if(c.command)row.append(make('code','',c.command));
    return row;
  });
  $('commands').replaceChildren(...(calls.length?calls:[make('div','workEmpty','Поки немає команд.')]));
  $('moreCalls').hidden=!more||w.limit>=240;
}
async function loadWork(manual=false){
  const w=work;
  if(!w||!workPage.open||document.hidden)return;
  clearTimeout(workTimer);
  const ticket=++w.ticket;
  try{
    const res=await api('work',{...chatRef(w),owner:w.owner,limit:w.limit},manual?'':w.version);
    if(w!==work||w.ticket!==ticket)return;
    $('workError').textContent='';
    if(res){
      w.data=res;w.version=res.version||'';
      drawWork(w);
      if(w.jump){$('commandHead').scrollIntoView({block:'start'});w.jump=false}
    }
  }catch(err){
    if(w===work&&ticket===w.ticket)$('workError').textContent=err.message;
  }finally{
    if(w===work&&ticket===w.ticket)workTimer=setTimeout(loadWork,2500);
  }
}
function filterWork(owner){
  work.owner=owner;work.limit=24;work.version='';work.jump=true;
  $('commands').replaceChildren();$('moreCalls').hidden=true;
  loadWork(true);
}
$('allCalls').onclick=()=>filterWork('');
$('mainCalls').onclick=()=>filterWork(work.id);
$('allAgents').onclick=()=>{if(work?.data){work.expanded=!work.expanded;drawWork(work)}};
$('moreCalls').onclick=()=>{work.limit=Math.min(240,work.limit+24);loadWork(true)};
$('refreshWork').onclick=()=>{spin('refreshWork');loadWork(true)};
$('showWork').onclick=()=>{
  if(!current||workPage.open)return;
  work={...chatRef(current),owner:'',ticket:0,limit:24,expanded:false};
  $('workChat').textContent=current.title;
  for(const id of ['agents','commands','agentTotal','agentLive','workFilter'])$(id).replaceChildren();
  $('moreCalls').hidden=true;$('allAgents').hidden=true;
  $('workError').textContent='Завантаження…';
  workPage.showModal();$('workScroll').scrollTop=0;
  clearTimeout(pollTimer);
  loadWork();
  workClock=setInterval(()=>{
    if(!document.hidden)for(const el of workPage.querySelectorAll('time[data-since]'))el.textContent=elapsed(now()-Number(el.dataset.since));
  },1000);
};
$('leaveWork').onclick=()=>workPage.close();
workPage.onclose=()=>{
  clearTimeout(workTimer);clearInterval(workClock);work=null;
  $('agents').replaceChildren();$('commands').replaceChildren();
  poll();
};
let pollTimer;
function poll(){
  clearTimeout(pollTimer);
  root.classList.toggle('paused',document.hidden||$('prefs').open);
  runClock();
  if(document.hidden)return;
  if(workPage.open){loadWork();return}
  if(!$('prefs').open&&!createDialog.open&&!profilePage.open&&!transferPage.open){if(current)sync();else refresh()}
  const fast=current&&(current.status==='busy'||!$('queued').hidden);
  pollTimer=setTimeout(poll,fast?1600:current?(current.status==='busy'?3200:5000):5500);
}
document.addEventListener('visibilitychange',poll);
prefs();
history.scrollRestoration='manual';
history.replaceState({},'','/');
rowHeight=parseInt(getComputedStyle(root).getPropertyValue('--row'),10);
drawProfiles();loadAccounts().then(()=>refresh(true));pollTimer=setTimeout(poll,6000);

// iOS Safari shrinks the visual viewport while the software keyboard is open.
if(window.visualViewport&&matchMedia('(pointer:coarse)').matches){
  const view=window.visualViewport;
  let nextFrame;
  function fit(){
    if(nextFrame)return;
    nextFrame=requestAnimationFrame(()=>{
      nextFrame=0;
      const editing=document.activeElement===$('draft')||document.activeElement===$('search')||document.activeElement===first;
      const keyboard=editing&&view.scale===1&&window.innerHeight-view.height>110;
      const atEnd=current&&feed.scrollHeight-feed.clientHeight-feed.scrollTop<80;
      document.body.classList.toggle('keyboard',keyboard);
      if(keyboard){
        document.body.style.setProperty('--visible',view.height+'px');
        document.body.style.setProperty('--offset',view.offsetTop+'px');
      }
      if(atEnd)feed.scrollTop=feed.scrollHeight;
      if(keyboard&&!current&&!createDialog.open&&shelf.scrollTop<$('hero').offsetHeight)shelf.scrollTop=$('hero').offsetHeight;
      scheduleRows();
    });
  }
  view.addEventListener('resize',fit);
  view.addEventListener('scroll',fit);
  document.addEventListener('focusout',fit);
}
