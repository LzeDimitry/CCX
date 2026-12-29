import MarkdownIt from 'markdown-it';
import DOMPurify from 'dompurify';
import hljs from 'highlight.js/lib/core';
import bash from 'highlight.js/lib/languages/bash';
hljs.registerLanguage('bash',bash);
import c from 'highlight.js/lib/languages/c';
hljs.registerLanguage('c',c);
import cpp from 'highlight.js/lib/languages/cpp';
hljs.registerLanguage('cpp',cpp);
import css from 'highlight.js/lib/languages/css';
hljs.registerLanguage('css',css);
import diff from 'highlight.js/lib/languages/diff';
hljs.registerLanguage('diff',diff);
import go from 'highlight.js/lib/languages/go';
hljs.registerLanguage('go',go);
import ini from 'highlight.js/lib/languages/ini';
hljs.registerLanguage('ini',ini);
import java from 'highlight.js/lib/languages/java';
hljs.registerLanguage('java',java);
import javascript from 'highlight.js/lib/languages/javascript';
hljs.registerLanguage('javascript',javascript);
import json from 'highlight.js/lib/languages/json';
hljs.registerLanguage('json',json);
import markdown from 'highlight.js/lib/languages/markdown';
hljs.registerLanguage('markdown',markdown);
import php from 'highlight.js/lib/languages/php';
hljs.registerLanguage('php',php);
import python from 'highlight.js/lib/languages/python';
hljs.registerLanguage('python',python);
import rust from 'highlight.js/lib/languages/rust';
hljs.registerLanguage('rust',rust);
import shell from 'highlight.js/lib/languages/shell';
hljs.registerLanguage('shell',shell);
import sql from 'highlight.js/lib/languages/sql';
hljs.registerLanguage('sql',sql);
import typescript from 'highlight.js/lib/languages/typescript';
hljs.registerLanguage('typescript',typescript);
import xml from 'highlight.js/lib/languages/xml';
hljs.registerLanguage('xml',xml);
import yaml from 'highlight.js/lib/languages/yaml';
hljs.registerLanguage('yaml',yaml);
const md = new MarkdownIt({
  html:false, breaks:true, linkify:true, typographer:false,
  highlight(text,lang){
    if(!lang||lang.length>28||text.length>40000||!hljs.getLanguage(lang))return '';
    try{return hljs.highlight(text,{language:lang,ignoreIllegals:true}).value}
    catch{return ''}
  }
});
md.renderer.rules.image=(tokens,i)=>md.utils.escapeHtml(tokens[i].content||'Зображення');
md.validateLink=url=>/^https?:\/\//i.test(url);
const allowed='p br hr h1 h2 h3 h4 h5 h6 ol ul li em strong s blockquote pre code a span table thead tbody tr td th'.split(' ');
window.renderMarkdown=(text)=>{
  const output=DOMPurify.sanitize(md.render(text),{
    RETURN_DOM_FRAGMENT:true,ALLOWED_TAGS:allowed,ALLOWED_ATTR:['href','class','start','title'],
    ALLOW_DATA_ATTR:false,ALLOW_ARIA_ATTR:false
  });
  output.querySelectorAll('a').forEach(a=>{
    if(!/^https?:\/\//i.test(a.getAttribute('href')||'')){a.removeAttribute('href');return}
    a.target='_blank';a.rel='noreferrer noopener';
  });
  output.querySelectorAll('table').forEach(table=>{
    const wrapper=document.createElement('div');
    wrapper.className='table-scroll';table.replaceWith(wrapper);wrapper.append(table);
  });
  output.querySelectorAll('li').forEach(li=>{
    const first=li.querySelector(':scope > p:first-child')||li;
    const node=first.firstChild;
    if(!node||node.nodeType!==3||!/^\[[ xX]\] /.test(node.data))return;
    const mark=document.createElement('span');
    mark.setAttribute('aria-label',node.data[1]===' '?'Заплановано':'Виконано');
    mark.className=node.data[1]===' '?'check':'check done';node.data=node.data.slice(4);first.prepend(mark);
  });
  return output;
};
