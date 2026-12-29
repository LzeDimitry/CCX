'use strict';
function copyText(value,source){
  const fallback=()=>{
    const tmp=document.createElement('textarea');
    tmp.className='clip';tmp.value=value;tmp.readOnly=true;
    document.body.append(tmp);tmp.focus({preventScroll:true});tmp.select();tmp.setSelectionRange(0,value.length);
    let ok=false;
    try{ok=document.execCommand('copy')}catch{}
    tmp.remove();
    if(ok){notice('Скопійовано');return}
    const range=document.createRange();range.selectNodeContents(source);
    const sel=window.getSelection();sel.removeAllRanges();sel.addRange(range);
    notice('Виділено. Натисни «Копіювати».');
  };
  if(window.isSecureContext&&navigator.clipboard?.writeText){
    navigator.clipboard.writeText(value).then(()=>notice('Скопійовано'),fallback);
  }else fallback();
}
function content(text){
  const a=make('article');
  try{a.append(window.renderMarkdown(text))}
  catch{a.replaceChildren()}
  if(!a.textContent.trim()&&text.trim()){a.textContent=text;a.className='plain';return a}
  a.querySelectorAll('pre').forEach(pre=>{
    const code=pre.querySelector('code');
    if(!code)return;
    const frame=make('div','snippet'),bar=make('div','codebar');
    const lang=code.className.replace(/^language-/,'').slice(0,28)||'code';
    const copy=make('button','copy','Копіювати');
    copy.onclick=()=>copyText(code.textContent,code);
    bar.append(make('span','',lang),copy);
    pre.replaceWith(frame);frame.append(bar,pre);
  });
  return a;
}
