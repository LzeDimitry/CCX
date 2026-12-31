// CCX mountain lake. Build the pixel scenes once, outside of the client.
const {writeFileSync}=require('node:fs'),{deflateSync}=require('node:zlib')
let W,H,P,palette,seed
const rnd=()=>((seed=seed*16807%2147483647)/2147483647)
const rand=n=>Math.floor(rnd()*n)
const rgb=h=>h.match(/../g).map(v=>parseInt(v,16))
function init(w,h,s){W=w;H=h;P=Buffer.alloc(w*h*3);seed=s}
function u32(n){const b=Buffer.alloc(4);b.writeUInt32BE(n>>>0);return b}
function chunk(type,b){const t=Buffer.concat([Buffer.from(type),b]);let c=-1;for(let x of t){c^=x;for(let i=0;i<8;i++)c=(c>>>1)^((c&1)?0xedb88320:0)}return Buffer.concat([u32(b.length),t,u32(~c)])}
function save(name){
 const buf=[];for(let y=0;y<H;y++)buf.push(Buffer.from([0]),P.subarray(y*W*3,(y+1)*W*3))
 writeFileSync(name+'.png',Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),chunk('IHDR',Buffer.concat([u32(W),u32(H),Buffer.from([8,2,0,0,0])])),chunk('IDAT',deflateSync(Buffer.concat(buf),{level:9})),chunk('IEND',Buffer.alloc(0))]))
}
const mix=(a,b,f)=>a.map((v,k)=>Math.round(v*(1-f)+b[k]*f))
const clamp=v=>Math.max(0,Math.min(1,v))
function dot(x,y,c,a=1){
 x=Math.round(x);y=Math.round(y)
 if(x<0||y<0||x>=W||y>=H)return
 let p=(y*W+x)*3
 for(let j=0;j<3;j++,p++)P[p]=Math.round(P[p]*(1-a)+c[j]*a)
}
function box(x,y,w,h,c,a=1){for(let i=0;i<w;i++)for(let j=0;j<h;j++)dot(x+i,y+j,c,a)}
function line(x,y,u,v,c,a=1){
 const n=Math.ceil(Math.max(1,Math.abs(u-x),Math.abs(v-y)))
 for(let j=0;j<=n;j++)dot(x+(u-x)*j/n,y+(v-y)*j/n,c,a)
}
function disc(x,y,r,c,a=1){for(let i=-r;i<=r;i++){const w=Math.floor(Math.sqrt(r*r-i*i));box(x-w,y+i,w*2+1,1,c,a)}}
const schemes=[
'100e2c 272059 59429f a15fc1 e477ad ffa987 fff0c0 ffd4be 975098 5e3d86 392960 201939 100f20 0f0e1b ffd293 ff978e',
'080f2b 15285c 26529b 3879bb 38bbce 89ede1 e8fff8 d7fdfc 506da3 304e8b 1b3368 10214a 09162b 0a111f a9fff9 59c5f9',
'180f29 392148 773254 ce525f f78056 ffd06f fff4c1 ffe0ae b54850 7c344e 532742 301934 190f22 140f18 ffe396 ff9f59',
'120f37 302580 6744be 9364f1 a899ee f5b6ef fff8ff eddeff 7f5bbc 493383 281d60 191636 0d0929 0b0822 ffc0ff e187ff',
'072427 0e4148 08726f 15ad97 66dba6 b0fbb6 fffaaf ffffa4 388c85 186662 0f454a 0b2738 071726 081325 f6ffa6 40dbc3',
'230e27 5b245d 992b71 d43984 ff5f8c ffa075 fff9b7 fff8ea c33b6f 7f306a 4a2157 221439 140e29 0b0a20 ffbf80 ff7192'
].map(row=>row.split(' ').map(rgb))
function gradient(y,stops,colors){
 const k=stops.findIndex(t=>y<=t)
 if(k<=0)return colors[k===0?0:colors.length-1]
 return mix(colors[k-1],colors[k],(y-stops[k-1])/(stops[k]-stops[k-1]))
}
function sky(w,h,cx,cy,r,p,theme){
 for(let y=0;y<h;y++){
  let base=gradient(y,[0,h*.23,h*.46,h*.69,h*.87,h],[...p.slice(0,6)])
  for(let x=0;x<w;x++){
   let z=Math.hypot(x-cx,y-cy)/r
   let col=mix(base,p[5],Math.floor(22*clamp(1-z/3.7)**2)/30)
   if(theme===1){
    const u=(x+y*.42),level=h*(.44+.16*Math.sin(u/45)+.06*Math.sin(u/17))
    const f=clamp(1-(level-y)/(h*.55))*clamp((level-y)/6)*(.45+.15*Math.sin(x*2+y)+.25*Math.sin(u/9))
    col=mix(col,p[5],Math.max(0,f))
   }
   dot(x,y,col)
  }
 }
 for(let i=0;i<w*h/145;i++){
  const x=rand(w),y=rand(h*.74)
  dot(x,y,p[7],rnd()*.7+.2)
  if(rand(16)===0){line(x-1,y,x+1,y,p[7],.62);line(x,y-2,x,y+2,p[7],.58);dot(x,y,p[6])}
 }
 for(let j=-r;j<=r;j++){
  let width=Math.floor(Math.sqrt(r*r-j*j))
  if(theme===2&&j>4&&(j-4)%5===0)continue
  box(cx-width,cy+j,width*2+1,1,mix(p[6],p[5],clamp((j/r+.4)*.55)))
 }
 if(theme===1){
  for(let j=0;j<16;j++)disc(cx+rand(r)-r*.7,cy+rand(r)-r*.35,rand(4)+1,p[4],.12)
 }
}
function clouds(x,y,w,h,p,k){
 const c=p[k]
 for(let j=0;j<9;j++){
  const a=x+rand(w*.8),b=y-rand(h)
  box(a,b,2+rand(w*.43),1+rand(2),c,.63)
  if(j%3===1)box(a-5,b+1,rand(w*.33),1,p[5],.44)
 }
 box(x,y,w,1,c,.68)
}
function pine(x,y,h,c){
 line(x,y-h,x,y,c)
 for(let j=2;j<h*.92;j++){
  const v=Math.floor((j*.13+1)*(.46+rnd()*.68))
  const at=y-h+j
  if(j%5===0)continue
  line(x,at,x-v,at+v*.48,c);line(x,at,x+v,at+v*.48,c)
  if(h>22){dot(x-v+1,at+v*.48+1,c);dot(x+v-1,at+v*.48+1,c)}
 }
}
function ridge(points,c,light,base,rough=1,trees=0){
 const ys=[]
 function split(x,y,x1,y1){
   if(x1-x<2){ys[x]=Math.round(y);ys[x1]=Math.round(y1);return}
   const u=(x+x1)>>1,v=(y+y1)*.5+(rnd()-.5)*Math.pow(x1-x,.64)*rough
   split(x,y,u,v);split(u,v,x1,y1)
 }
 for(let i=1;i<points.length;i++)split(...points[i-1],...points[i])
 for(let x=0;x<ys.length;x++){
  const y=ys[x]
  if(y>base)continue
  line(x,y,x,base,c)
 }
 for(let x=0;x<ys.length;x++){
  const y=ys[x]
  if(y>base)continue
  if(light&&ys[Math.max(0,x-2)]<y+1&&rnd()<.88){
   const d=rand(6)+1
   for(let k=0;k<d;k++)if(y+k>=ys[x-k]&&y+k<=base)dot(x-k,y+k,light,.9-k*.1)
  }
  if(trees&&rand(3)===0)pine(x,y+1,rand(trees)+2,c)
 }
 return ys
}
function reflect(y0,x,p){
 for(let y=y0;y<H;y++){
  const k=(y-y0)/(H-y0)
  box(0,y,W,1,mix(p[9],p[11],k))
  for(let n=0;n<W/8;n++)box(rand(W),y,1+rand(10),1,rand(2)?p[8]:p[11],rnd()*.65)
  for(let n=0;n<5;n++)box(x+Math.floor((rnd()-.5)*(30+k*34))-3,y,1+rand(9),1,rand(3)?p[5]:p[7],rnd()*(1-k)*.8)
 }
}
function house(x,y,w,p){
 const h=Math.round(w*.52),c=p[12]
 box(x,y-h,w,h,c);box(x+2,y-h+3,w-4,h-5,p[11])
 for(let i=0;i<w-4;i+=5){box(x+3+i,y-h+5,3,h-8,p[15]);box(x+3+i,y-h+5,2,3,p[6])}
 line(x,y-5,x+w,y-5,c)
 for(let j=0;j<8;j++)box(x-5+j,y-h-j,w+10-j*2,1,c)
 line(x-5,y-h-1,x+2,y-h-8,p[8]);line(x+2,y-h-8,x+w-3,y-h-8,p[9])
 box(x+w-7,y-h-12,3,8,c);box(x+w-8,y-h-12,5,1,c)
}
function scene(theme,name){
 init(320,143,6356+theme*452)
 const p=schemes[theme],cx=222,cy=62
 sky(W,99,cx,cy,23,p,theme)
 for(let i=0;i<23;i++)clouds(rand(340)-30,34+rand(51),10+rand(65),1+rand(5),p,1+rand(3))
 clouds(183,69,30,3,p,4);clouds(229,54,48,3,p,4)
 ridge([[0,56],[94,58],[116,73],[168,47],[192,73],[209,80],[224,91],[251,72],[267,68],[299,45],[319,60]],p[8],p[5],101,1.33)
 ridge([[0,72],[86,73],[136,54],[177,81],[201,87],[228,96],[268,75],[292,60],[319,72]],p[9],p[4],102,1.14)
 ridge([[0,63],[109,76],[146,73],[179,88],[217,98],[255,94],[278,82],[319,64]],p[10],p[8],101,.8,3)
 reflect(101,cx,p)
 for(let i=0;i<65;i++){let x=100+rand(179),y=100-rand(5);box(x,y,rand(2)+1,1,p[14],.45+rnd()*.5);if(rand(4)===0)dot(x,103,p[5],.5)}
 ridge([[0,50],[91,102],[119,92],[158,100],[188,111],[202,113],[222,134],[250,113],[295,87],[319,94]],p[11],null,112,1.1,9)
 ridge([[0,92],[65,107],[122,114],[154,116],[176,122],[194,143],[221,150],[245,125],[252,111],[269,108],[318,93],[319,94]],p[12],null,143,1.15,4)
 for(let i=0;i<23;i++){const x=rand(167);pine(x,126,Math.floor(9+(171-x)*rnd()*.31),p[12])}
 for(let i=0;i<9;i++){const x=rand(115);pine(x,110,rand(35)+17,p[12])}
 house(267,109,27,p)
 for(let x=246;x<295;x+=4)line(x,107,x,112,p[12])
 line(246,107,292,107,p[12])
 for(let i=0;i<4;i++){const x=251+rand(49);pine(x,114,13+rand(15),p[12])}
 pine(257,112,37,p[12]);pine(302,111,59,p[12]);pine(317,101,74,p[12]);pine(308,113,39,p[12])
 for(let i=0;i<10;i++)pine(277+rand(43),141,25+rand(42),p[13])
 // The lit line down the mountainside.
 for(let i=0;i<10;i++){const x=266-i*3,y=112+i*2+Math.round(Math.sin(i)*2);box(x,y,2,1,p[14],.72)}
 for(let x=0;x<W;x++)for(let y=0;y<H;y++){
  const left=.86*clamp((186-x)/117)*clamp((y+9)/47)
  const fade=clamp((y-112)/30)
  dot(x,y,p[13],Math.max(fade*fade,left))
 }
 save(name)
}
scene(0,'dusk');scene(1,'frost');scene(2,'ember')
function badge(i){
 init(40,40,126+i*421)
 const scheme=[3,1,5,4,0,2,3,1,5,0,4,2,1,5,3,4][i], p=schemes[scheme]
 const dark=p[12],light=p[6],ink=p[13]
 sky(40,36,26,14,7,p,scheme)
 if(i%4===3||i===5||i===12||i===2||i===9)reflect(28,25,p)
 switch(i){
 case 0: case 14: case 10:{
  for(let y=0;y<40;y++)box(0,y,40,1,mix(p[0],p[2],y/50))
  for(let j=0;j<48;j++)dot(rand(40),rand(40),p[7],.35+rnd()*.62)
  if(i===14){
   for(let j=0;j<10;j++)line(6+j,22+j*.4,36+j,1+j,p[4],.8)
   disc(12,26,6,p[5]);disc(12,26,4,light);line(12,18,12,33,light);line(5,26,19,26,light)
  }else if(i===10){
   for(let j=0;j<19;j++){const r=Math.floor(1+Math.min(j,18-j)*.53)
    box(16-r,11+j,2*r,1,p[4]);box(16-r,11+j,r,1,p[6]);line(16,11+j,16+r,11+j,p[3])}
   for(let j=0;j<12;j++)line(26,16+j,26-Math.min(j,11-j),16+j,p[5])
   line(5,11,9,11,p[7]);line(7,9,7,13,p[7])
  }else{
   for(let j=-10;j<=10;j++){
    const r=Math.floor(Math.sqrt(110-j*j))
    box(20-r,19+j,r*2,1,gradient(j,[-10,-4,2,8,10],[light,p[5],p[4],p[2],p[1]]))
   }
   for(let t=0;t<160;t++){
    const a=t*Math.PI/160,u=17*Math.cos(a),v=5*Math.sin(a)
    box(19+u,19+v-u*.4,2,1,p[6])
    dot(20+u,21+v-u*.4,p[5])
   }
   line(3,24,10,19,p[4]);line(36,11,30,11,p[4])
  }
  break
 }
 case 1: case 15:
  ridge([[0,24],[10,17],[20,7],[31,20],[39,24]],p[9],light,39,.8)
  for(let j=0;j<17;j++){const x=20-j;line(x,7+j,x+Math.floor(j*.75),7+j,j<6?light:p[5],1-j*.045)}
  ridge([[0,22],[17,33],[33,24],[39,19]],p[11],p[8],39,.7,4)
  for(let j=0;j<5;j++)pine(rand(40),39,7+rand(8),ink)
  break
 case 2:
  for(const x of [10,27]){box(x,10,3,27,dark);line(x+1,12,x+1,24,p[9])}
  box(5,10,30,3,dark);box(7,16,26,2,dark);box(18,12,4,5,dark)
  line(3,8,11,10,dark);line(36,8,29,10,dark)
  line(0,36,39,36,dark);box(0,37,40,3,ink)
  break
 case 3:case 12:
  ridge([[0,17],[14,26],[29,27],[39,17]],p[10],p[8],28,.75,4)
  for(let x of [1,7,34,39])pine(x,37,rand(14)+11,ink)
  ridge([[0,32],[23,41],[39,33]],ink,null,39)
  break
 case 4:case 8:
   for(let j=0;j<2;j++)for(let x=0;x<40;){
    let w=rand(6)+3,h=rand(17)+9
    if(x>=17&&x<=26)h=8+rand(6)
    box(x,40-h,w,h,j?ink:p[9]);line(x+2,38-h,x+2,40-h,p[11])
    for(let y=42-h;y<40;y+=3)for(let k=x+1;k<x+w;k+=3)if(rand(2))box(k,y,1,2,rand(2)?p[6]:p[4])
    x+=w+1
   }
   line(10,6,10,19,ink);dot(10,6,light);box(9,12,3,18,ink)
   break
 case 5:
  ridge([[0,23],[9,26],[19,34],[39,41]],dark,null,39)
  box(11,13,5,18,light);box(11,20,5,4,p[3]);box(10,12,7,2,dark);box(10,16,7,2,dark);box(13,10,2,3,dark)
  break
 case 6:
  ridge([[0,22],[26,31],[39,22]],p[10],p[8],39)
  box(10,15,4,21,ink);box(14,22,12,9,ink);box(25,13,5,19,ink);box(18,10,4,14,dark)
  for(let [x,y] of [[10,15],[25,13],[18,10]]){
   for(let j=0;j<6;j++)box(x-1+Math.floor(j/2),y-j,7-j,1,ink)
   box(x+1,y+3,1,3,light)
  }
  box(0,32,40,8,ink);break
 case 7:
  box(0,31,40,9,ink);box(6,30,28,1,ink)
  disc(17,22,6,ink);disc(17,29,6,ink);line(21,31,27,27,ink);line(27,27,27,24,ink)
  for(let j=0;j<5;j++){box(12,14+j,j+1,1,ink);box(22-j,14+j,j+1,1,ink)}
  break
 case 9:case 13:
  for(let j=0;j<6;j++)line(j,40,j+6,13,dark)
  line(7,20,17,9,dark);line(8,16,30,5,dark)
  for(let j=0;j<100;j++)box(rand(33)-5,rand(12)+2,rand(4)+1,rand(4)+1,[p[2],p[4],p[7],p[9]][rand(4)])
  for(let i=0;i<17;i++)dot(rand(36),rand(32),p[7])
  break
 case 11:
  ridge([[0,15],[12,23],[26,27],[39,18]],p[9],p[4],28,.7)
  ridge([[0,24],[18,31],[24,31],[39,23]],dark,null,39,.4)
  house(12,33,15,p);pine(5,38,28,ink);pine(33,38,20,ink)
 }
 return P
}
const tiles=Array.from({length:16},(_,i)=>badge(i))
init(160,160,234)
for(let i=0;i<16;i++)for(let y=0;y<40;y++){
 tiles[i].copy(P,((Math.floor(i/4)*40+y)*160+(i%4)*40)*3,y*120,y*120+120)
}
save('tiles')
// A pixel-cut CCX monogram, shared with the home-screen icon.
init(64,64,330)
const p=schemes[0]
sky(64,55,45,19,10,p,0)
ridge([[0,24],[13,14],[43,40],[63,24]],p[10],p[4],63,.9)
ridge([[0,31],[39,44],[63,27]],p[13],null,63,.85,5)
const font=['011111','110000','110000','110000','110000','110000','011111']
const cross=['110011','110011','011110','001100','011110','110011','110011']
for(let k=0;k<3;k++)for(let j=0;j<7;j++)for(let i=0;i<6;i++)if((k===2?cross:font)[j][i]==='1')box(12+14*k+2*i,31+2*j,2,2,k===2?rgb('ffabb8'):rgb('fffbff'))
const logo=P;init(512,512,0)
for(let i=0;i<64*64;i++)box(i%64*8,Math.floor(i/64)*8,8,8,logo.subarray(i*3,i*3+3))
save('icon')
