// Moonlit pavilion. Art coordinates are local to each interchangeable cel.
const line='#473959',ink='#2a213c',silk='url(#silk)',hair='url(#hair)',skin='url(#skin)',violet='#9185ba',blue='#435485',gold='#f9d497'
const grad=(name,colors,x=0,y=1)=>'<linearGradient id="'+name+'" x2="'+x+'" y2="'+y+'">'+colors.map((c,i)=>'<stop stop-color="'+c+'" offset="'+i/(colors.length-1)+'"/>').join('')+'</linearGradient>'
const defs=grad('hair',['#efe9ff','#fffefd','#d8d1ef','#9383be'],.36,1)+grad('silk',['#a398c6','#faf3ff','#ffffff','#c3b6de','#f9f7ff'],1,.34)+grad('skin',['#efb3c1','#ffe6df','#fff5ef','#f8c9cd'])+grad('iris',['#302047','#715189','#b59beb','#c8f1ff'])+grad('night',['#15182f','#4a477b','#b87999','#ffd7b4'])+grad('sea',['#a6759e','#373859','#14192e'])+grad('veil',['#4e427d','#9e94ce','#f5e1ff'],.6,1)+grad('blue',['#222142','#464473','#766daa','#282a54'],1,.3)
export const svg=(w,h,s)=>'<svg xmlns="http://www.w3.org/2000/svg" width="'+w+'" height="'+h+'" viewBox="0 0 '+w+' '+h+'"><defs>'+defs+'</defs><g stroke-linejoin="round" stroke-linecap="round">'+s+'</g></svg>'
const p=(d,c='none',s=line,w=1.6)=>'<path d="'+d+'" fill="'+c+'" stroke="'+s+'" stroke-width="'+w+'"/>'
const e=(x,y,rx,ry,c,s='none',w=1)=>'<ellipse cx="'+x+'" cy="'+y+'" rx="'+rx+'" ry="'+ry+'" fill="'+c+'" stroke="'+s+'" stroke-width="'+w+'"/>'
const g=(t,content,o=1)=>'<g opacity="'+o+'" transform="'+t+'">'+content+'</g>'
const at=(x,y,s,o=1)=>g('translate('+x+' '+y+')',s,o)
const rep=(n,draw)=>Array.from({length:n},(_,i)=>draw(i)).join('')
const both=s=>s+g('scale(-1 1)',s)
const jewel=(x,y,r=1)=>g('translate('+x+' '+y+') scale('+r+')',p('M0 -14L9 0 0 16 -9 0Z',gold,line,1.2)+p('M0 -10L6 0 0 11 -6 0Z','#8475ca',line,1)+p('M0 -10V5L-6 0Z','#e2ffff','none'))
const rosette=(x,y,r)=>g('translate('+x+' '+y+') scale('+r+')',rep(6,i=>g('rotate('+60*i+')',p('M-5 2C-29 -21 12 -31 10 -9Q10 -3 0 6','none',line,8)+p('M-5 2C-29 -21 12 -31 10 -9Q10 -3 0 6','none','#fff9fa',5)))+e(0,0,5,5,gold,line))
const spark=(x,y,r)=>g('translate('+x+' '+y+') scale('+r+')',p('M0 -12Q1 0 8 0Q1 0 0 12Q-1 0 -8 0Q-1 0 0 -12','#fff9df','none'))
export function sky(){
 let seed=413
 const rand=()=>((seed=seed*16807%2147483647)/2147483647)
 const ridge=(h,a,c)=>p('M0 1080 L0 '+h+rep(95,i=>' L'+i*21+' '+(h-a*(rand()*.3+.65*Math.sin(.12*i)**2)))+' V1080Z',c,'none')
 const arch=p('M0 0H610Q185 38 144 440V1080H0Z','#17172e','none')+p('M0 0H715Q176 45 158 460V1080','none','#bf8e82',4)+p('M129 0V1080M89 0V1080','none','#665172',7)+rep(3,i=>at(108,244+306*i,rosette(0,0,1.45),.64))
 return p('M0 0H1920V1080H0Z','url(#night)','none')+rep(290,()=>e(rand()*1920,rand()*580,.7+rand()*1.6,1.5,'#ffead2'))+
 rep(13,i=>e(480,297,165+i*6,165+i*6,'#ffeace0a'))+e(480,297,165,165,'#ffe7ce')+e(480,297,190,190,'none','#ffdbab',1.6)+rep(12,i=>g('translate(480 297) rotate('+i*30+')',spark(0,190,.8)))+
 rep(22,()=>at(rand()*1800,210+rand()*320,p('M-230 0Q0 -12 226 0Q176 12 -120 6Z','#fbe6fc','none'),.16))+
 ridge(727,200,'#877399')+ridge(738,146,'#514d7c')+p('M0 714H1920V1080H0Z','url(#sea)','none')+
 rep(300,i=>at(rand()*1920,714+rand()*315,e(0,0,rand()*53,rand()*2,'#e9c7df'),.14))+
 rep(95,()=>at(480+(rand()-.5)*350,713+rand()*270,e(0,0,rand()*60,1.6,'#ffd597'),.55))+
 both('')+p('M0 885H1920V906H0Z M0 1010H1920V1080H0Z','#151832',line)+rep(23,i=>at(i*90,905,p('M-4 0H4V120H-4Z','#191832')+jewel(0,55,1.3)))+p('M0 885H1920M0 1010H1920','none','#efbb90',3)+arch+g('translate(1920 0) scale(-1 1)',arch)
}
export const backHair=at(370,20,both(p('M-22 86Q141 -10 166 177C180 330 346 380 290 487Q289 420 231 405C366 574 186 576 299 788Q228 777 212 723Q227 880 103 945Q142 886 97 856L0 1050 -32 761Z',hair)+p('M115 218C86 451 368 520 208 712Q284 542 101 440C226 649 86 693 158 801Q99 789 57 711L21 291Z','#9580b8','none')+p('M150 225C170 394 365 490 240 556Q296 483 145 382C213 526 276 521 213 666Q228 576 106 481Q44 409 65 341Z',hair,violet)+p('M108 258Q131 468 254 484M210 367C380 427 262 553 339 560M235 601Q271 725 197 824','none','#f2edff',3)))
export const wing=at(8,8,p('M0 195Q114 214 200 39L194 10Q213 12 244 39C412 109 537 275 553 471C506 318 402 252 361 342C337 243 259 268 245 324Q194 259 123 326L10 331Z','url(#veil)',line,3)+
 p('M20 251Q130 196 213 40Q108 257 132 321Q171 277 245 324L225 63Q273 289 361 342Q286 157 245 65Q408 229 553 471Q500 184 224 41Z','#baaada88','none')+
 ['M0 196Q123 206 210 31Q500 143 553 470','M210 45Q354 167 361 342','M216 43Q270 171 245 324','M210 45Q108 206 123 326'].map((d,i)=>p(d,'none',line,i?7:18)+p(d,'none','#ebe5ff',i?5:15)).join('')+
 p('M195 42L184 0Q224 12 230 44L216 62Z',silk)+rep(6,i=>e(28+i*17,198-i*i*1.5,6,4,'white')))
const horn=p('M85 118Q107 91 105 64L118 70Q140 31 119 3Q158 18 158 64L168 60Q163 86 170 100L180 94Q171 153 134 166Z',silk,line,2.5)+p('M98 104L127 123 163 119M108 81L135 99 163 94M124 59L141 76 157 71M132 36L144 48 153 47M113 137L132 147 151 146','none',violet,2)
const ear=p('M114 241L206 214Q179 252 127 265Z',skin)+p('M133 249L186 226 158 247Z','#e4a2b2','none')
export function head(turn,blink,voice,gaze=0){
 const eye=(r)=>{
 const lid=p('M-35 2Q-12 -27 27 -13L41 -20 33 -9 45 -11 33 -3Q23 -11 5 -10Q-17 -10 -35 2Z',ink,ink,1)
 const iris=at(gaze,1,e(0,3,16,18,'url(#iris)',ink,1.6)+e(0,1,7,12,'#37254f')+e(-7,-5,5,4,'white')+e(7,10,2.7,2.6,'white')+spark(-3,14,.39))
 return g('translate('+(r*(turn&&r<0?46:54))+' 0) scale('+(r*(turn&&r<0?.72:1))+' 1)',
 p('M-26 -29Q-8 -41 27 -35Q1 -36 -26 -27','#8c6384','#8c6384',1)+
 (blink===2?p('M-33 5Q0 21 38 -1L32 8Q0 25 -33 5Z',line,line):g('scale(1 '+(blink?.46:1)+')',p('M-34 3Q-9 -25 30 -7Q22 29 -19 19Z','white','#c58193')+iris+lid+p('M-23 -14Q-5 -23 19 -20M-4 22Q21 23 27 10M29 8L36 7','none','#945e75',1.6)))+
 rep(5,i=>p('M'+(5*i-3)+' 35l3 -7','none','#eeaaa8',1.3)))
 }
 const fringe=p('M-1 75C-115 53 -171 147 -144 276Q-138 245 -116 206C-117 232 -95 257 -68 263Q-105 225 -75 143Q-72 199 -5 222Q-33 200 -26 150Q-15 205 19 222Q24 210 20 178Q60 213 91 206L73 142Q133 224 104 273Q158 232 135 152Q102 45 -1 75Z',hair,line,1.8)
 return at(235,4,both(horn+ear)+p('M-143 206Q-154 87 -22 66Q148 40 144 220L119 288Q69 323 '+(-turn*27)+' 354Q-114 308 -126 268Z',skin,line,2.6)+
 at(-turn*27,230,eye(-1)+eye(1)+p('M-3 43l-4 4 6 1','none','#b17783',1.6)+
 (voice?e(0,72,voice===1?11:17,voice===1?5:11,'#ac536c',line,1.4)+e(0,voice===1?74:77,voice===1?6:12,voice===1?2:4,'#ffb2b9'):p('M-12 71Q-1 75 12 70','none','#984f65',2)))+
 both(p('M8 69Q109 42 164 157Q203 248 214 247Q195 251 161 217C147 334 79 348 122 453Q68 394 112 282Q138 113 8 69Z',hair)+p('M140 154Q143 277 102 327M160 160Q173 291 213 304Q156 291 155 248','none','#ac9ecd',1.8))+
 at(-turn*10,0,fringe+p('M-7 79Q-38 2 42 32Q-3 24 -7 79Z',silk)+p('M-3 87Q-77 85 -60 175M-115 160Q-65 39 3 81M-26 113Q-48 177 -6 215M6 85Q84 99 93 184M13 126Q16 176 67 198','none','#c6b7d6',2)+p('M-118 149Q-42 94 92 141L64 126 65 137 -27 120 -33 132 -72 132Z','#ffffffb0','none'))+
 at(146,184,rosette(0,0,1.55)+p('M5 32L16 141M12 75L26 116','none',line,3)+jewel(10,75,.74)+jewel(17,146,.94)+jewel(26,114,.41)))
}
export function gown(dark){
 const cloth=dark?'url(#blue)':silk
 return at(356,6,p('M-49 0H49L55 90Q178 98 202 163L239 394L180 415L140 253L118 304Q89 365 155 521L-155 521Q-95 358 -118 304L-140 253L-180 415L-239 394L-202 163Q-178 98 -55 90Z',skin)+
 both(p('M0 71L61 86Q57 156 146 188Q158 253 112 334Q89 370 261 764L0 775Z',cloth)+
 p('M71 122Q87 175 145 194M2 97Q44 135 117 155M108 319Q60 356 0 363','none',dark?gold:violet,3)+
 p('M139 202Q109 287 23 300Q56 311 97 294Q65 342 14 353L109 323Z',dark?'#39345d':'#cec1df','none')+
 p('M78 368Q106 547 74 741L192 756Q135 556 78 368Z',dark?'#2f315a':'#d7cde9','none')+
 p('M0 428L128 398M0 438L135 408','none',gold,5)+rosette(139,410,1.35)+jewel(148,470,1.2)+
 p('M157 181L211 165 222 211 167 233Z',cloth)+rosette(192,187,.75))+
 p('M-55 34Q0 66 55 34L64 90 0 130 -64 90Z',cloth)+jewel(0,94,1.5)+rep(6,i=>jewel(0,150+i*31,i%2?.48:.93))+
 p('M-226 369Q-301 437 -270 569L-354 800 -154 800Q-202 575 -167 396Z',cloth)+
 p('M-188 393Q-226 516 -205 598L-184 568 -190 670','none',dark?gold:violet,3)+rosette(-196,390,1))
}
export const wrist=at(90,8,p('M-27 186Q-24 140 -44 109L-74 70Q-76 57 -64 61L-37 85 -47 28Q-49 12 -38 17L-22 71 -23 11Q-19 -3 -11 8L-6 67 0 18Q5 3 12 15L11 72 26 38Q39 28 38 46L30 103Q29 121 18 137L25 186Z',skin)+
 p('M-31 91Q-5 100 -4 116M-21 72L-20 87M-6 67V83M10 75V86','none','#cb899c',2)+p('M-31 159L26 157 28 263 -35 268Z',silk)+rosette(0,158,.69))
export const sleeve=at(175,3,p('M-46 4L49 0Q50 101 147 227Q99 202 109 310Q36 259 -29 347Q-27 274 -132 308Q-84 265 -152 220Q-56 154 -46 4Z',silk)+p('M-29 18L-80 236 -23 180 -29 335 31 186 88 274 12 48 34 230Z','#cfc0e1','none')+p('M-45 27L51 21M-137 219Q-91 224 -93 285M86 278L53 243','none',violet,3)+jewel(0,33,1.25))
export const forearm=p('M20 280Q8 170 8 16L64 15Q90 154 83 278Q68 330 20 280Z',skin)+p('M12 90L71 77 82 261 18 278Z',silk)+rosette(49,211,.71)
export const drift=rep(13,i=>at(20+(i*173)%510,24+(i*101)%390,spark(0,0,i%3?.62:1.4)))
export const mirror=s=>g('translate(571 0) scale(-1 1)',s)
