// Moonlit pavilion. Art coordinates are local to each interchangeable cel.
const line='#473959',ink='#2a213c',silk='url(#silk)',hair='url(#hair)',skin='url(#skin)',violet='#9185ba',blue='#435485',gold='#f9d497'
const grad=(name,colors,x=0,y=1)=>'<linearGradient id="'+name+'" x2="'+x+'" y2="'+y+'">'+colors.map((c,i)=>'<stop stop-color="'+c+'" offset="'+i/(colors.length-1)+'"/>').join('')+'</linearGradient>'
const defs='<radialGradient id="flush"><stop stop-color="#ff8d90" stop-opacity=".38"/><stop offset="1" stop-color="#ff9d97" stop-opacity="0"/></radialGradient>'+grad('hair',['#efe9ff','#fffefd','#d8d1ef','#9383be'],.36,1)+grad('silk',['#a398c6','#faf3ff','#ffffff','#c3b6de','#f9f7ff'],1,.34)+grad('skin',['#efb3c1','#ffe6df','#fff5ef','#f8c9cd'])+grad('iris',['#302047','#715189','#b59beb','#c8f1ff'])+grad('night',['#15182f','#4a477b','#b87999','#ffd7b4'])+grad('sea',['#a6759e','#373859','#14192e'])+grad('veil',['#4e427d','#9e94ce','#f5e1ff'],.6,1)+grad('blue',['#222142','#464473','#766daa','#282a54'],1,.3)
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
 const lid=p('M-36 4Q-16 -23 19 -16Q33 -11 40 -20L35 -11 46 -14 32 -4Q10 -21 -19 -7Z M21 -13L28 -21 26 -13Z',ink,ink,1)
 const iris=at(r*(gaze-4*turn),1,e(0,2,15.5,17.3,'url(#iris)',ink,1.4)+e(0,-1,6.7,11.5,'#382455')+
 p('M-13 5Q-1 21 13 6Q10 19 0 19Q-11 18 -13 5','#c19bfa','none')+e(-6*r,-6,5,3.6,'white')+e(8*r,5,2.3,2,'white')+spark(-4,13,.4))
 return g('translate('+(r*54+(r<0?18:2)*turn)+' '+(r<0?3*turn:0)+') scale('+(r*(r<0?1-.42*turn:1+.04*turn))+' 1)',
 e(13,31,46,20,'url(#flush)')+p('M-26 -29Q-8 -41 27 -35Q1 -36 -26 -27','#8c6384','#8c6384',1)+
 (blink===2?p('M-33 5Q0 21 38 -1L32 8Q0 25 -33 5Z',line,line):g('scale(1 '+(blink?.46:1)+')',p('M-34 3Q-9 -25 30 -7Q22 29 -19 19Z','white','#c58193')+iris+lid+p('M-23 -14Q-5 -23 19 -20M-4 22Q21 23 27 10M29 8L36 7','none','#945e75',1.6)))+
 rep(5,i=>p('M'+(5*i-3)+' 35l3 -7','none','#eeaaa8',1.3)))
 }
 const fringe=p('M-1 75C-115 53 -171 147 -144 276Q-138 245 -116 206C-117 232 -95 257 -68 263Q-105 225 -75 143Q-72 199 -5 222Q-33 200 -26 150Q-15 205 19 222Q24 210 20 178Q60 213 91 206L73 142Q133 224 104 273Q158 232 135 152Q102 45 -1 75Z',hair,line,1.8)
 const chin=-47*turn
 const cheek=p('M-133 208Q-143 64 3 65Q153 69 130 232C119 307 '+(48-28*turn)+' 326 '+chin+' 351C'+(chin-13)+' 353 -109 301 -117 277Q-126 249 -133 208Z',skin,'#855e77',2.1)
 const near=p('M8 69Q109 42 164 157C188 221 184 255 218 270Q184 261 157 210C154 326 51 357 151 444Q80 419 92 351C108 290 159 142 8 69Z',hair)+
 p('M142 160C167 294 52 348 128 428Q79 373 106 324Q146 211 142 160M154 197Q189 275 210 268Q187 261 154 197','#aba0cd','none')+
 p('M123 163C164 279 36 360 86 417M147 120Q220 194 183 256M159 166C172 288 99 299 152 351Q133 304 178 275','none','#887da9',1.35)
 const fall=p('M-15 71C-117 96 -137 164 -135 248C-133 302 -73 327 -112 409C-48 353 -108 271 -102 220Q-106 119 -15 71Z',hair)+
 p('M-102 165C-135 278 -51 314 -87 378M-120 120Q-173 220 -133 285Q-176 254 -148 197','none',violet,1.5)
 const shadow=p('M-116 175L-93 222 -89 193Q-61 224 -11 229L-21 201Q7 233 27 229L24 199Q62 223 95 211L78 151Z','#d187a653','none')
 return at(235,4,at(-turn*18,0,both(horn))+at(-27*turn,0,ear)+at(-4*turn,0,g('scale(-1 1)',ear))+cheek+
 at(-turn*24,2,shadow)+at(-turn*50,233,eye(-1)+eye(1)+
 at(-turn*8,0,p('M-3 34L-8 43 -2 44','none','#b17783',1.35)+p('M-2 37L1 41 -3 41Z','white','none'))+
 at(5*turn,0,(voice?g('translate(0 68) scale('+(voice===1?.66:1)+' '+(voice===1?.4:1)+')',p('M-15 -3Q-1 -7 15 -4Q13 12 1 13Q-11 12 -15 -3','#994565','#943b60',1.5)+p('M-10 6Q0 -1 11 5Q1 18 -10 6','#ffb3bd','none')+p('M-13 -3Q-3 -6 14 -4Q5 0 -13 -3','white','none')):p('M-14 67Q0 73 15 65','none','#984f65',2))+e(0,77,5,1.2,'white')))+
 at(-turn*15,0,fall)+at(-turn*27,0,near)+
 at(-turn*24,0,fringe+p('M-7 79Q-38 2 42 32Q-3 24 -7 79Z',silk)+p('M-3 87Q-77 85 -60 175M-115 160Q-65 39 3 81M-26 113Q-48 177 -6 215M6 85Q84 99 93 184M13 126Q16 176 67 198','none','#c6b7d6',2)+p('M-12 73C-79 93 -57 173 -21 201M-36 72Q-132 98 -135 229M-4 83C-14 135 21 200 50 208M37 87Q105 114 102 195M-42 100Q-61 165 -80 186','none','#a39abb',1.2)+p('M-118 149Q-42 94 92 141L64 126 65 137 -27 120 -33 132 -72 132Z','#ffffffb0','none'))+
 at(146-31*turn,184,rosette(0,0,1.55)+p('M5 32L16 141M12 75L26 116','none',line,3)+jewel(10,75,.74)+jewel(17,146,.94)+jewel(26,114,.41)))
}
export function gown(dark){
 const cloth=dark?'url(#blue)':silk
 return at(356,6,p('M-49 0H49Q41 84 55 90Q178 98 202 163L239 394L180 415L140 253L118 304Q89 365 155 521L-155 521Q-95 358 -118 304L-140 253L-180 415L-239 394L-202 163Q-178 98 -55 90Z',skin)+
 both(p('M0 57Q30 74 61 86Q57 156 146 188Q158 253 112 334Q89 370 261 764L0 775Z',cloth)+
 p('M71 122Q87 175 145 194M2 97Q44 135 117 155M108 319Q60 356 0 363','none',dark?gold:violet,3)+
 p('M139 202Q109 287 23 300Q56 311 97 294Q65 342 14 353L109 323Z',dark?'#39345d':'#cec1df','none')+
 p('M78 368Q106 547 74 741L192 756Q135 556 78 368Z',dark?'#2f315a':'#d7cde9','none')+
 p('M7 354Q70 345 108 319Q63 368 7 354M11 315Q81 297 104 273Q87 310 11 315M4 451Q47 423 122 425Q46 439 4 451',dark?'#9698d4':'#fff','none')+
 p('M9 378Q92 356 109 326M5 391Q77 383 114 346M50 115Q84 178 142 197M84 447Q90 601 174 746','none',dark?'#b9a4c7':'#a098c2',1.2)+
 p('M0 428L128 398M0 438L135 408','none',gold,5)+rosette(139,410,1.35)+jewel(148,470,1.2)+
 p('M157 181L211 165 222 211 167 233Z',cloth)+rosette(192,187,.75))+
 p('M-55 34Q0 66 55 34L64 90 0 130 -64 90Z',cloth)+jewel(0,94,1.5)+rep(6,i=>jewel(0,150+i*31,i%2?.48:.93))+
 p('M-226 369Q-301 437 -270 569L-354 800 -154 800Q-202 575 -167 396Z',cloth)+
 p('M-188 393Q-226 516 -205 598L-184 568 -190 670','none',dark?gold:violet,3)+rosette(-196,390,1))
}
// The hand rests at the collar before unfolding into a soft three-quarter wave.
export function hand(open){
 const fingers=open?'M-22 156Q-18 130 -34 114L-63 88Q-69 77 -57 81L-30 95Q-25 89 -33 73L-55 34Q-58 24 -48 28L-18 70 -38 16Q-40 6 -30 10L-5 66 -13 17Q-12 8 -5 14L10 70 15 36Q21 28 24 38L23 86Q26 107 14 132L22 170Z':
 'M-24 162L-36 110 -67 86Q-77 75 -62 78L-35 91 -60 65Q-65 53 -53 57L-36 69 -49 52Q-53 41 -41 45L-11 65 -24 43Q-28 33 -16 37L12 68Q32 90 15 129L23 170Z'
 return at(90,8,p(fingers,skin,'#855e77',1.7)+p('M-30 97Q-2 107 -5 128Q4 104 -30 97M-21 131Q0 152 16 126L22 159 -21 157','#efb1bd','none')+
 p(open?'M-18 70L-15 79M-5 66L-1 77M10 70L11 79':'M-36 69L-13 84M-11 65L0 79M-35 91L-23 95','none','#c77f98',1.6)+p('M-24 140L20 138 26 231 -27 228Z',silk)+p('M-24 145L21 144M-25 174L24 167','none',gold,3)+rosette(0,158,.56))
}
export const sleeve=at(175,3,p('M-46 4L49 0Q50 101 147 227Q99 202 109 310Q36 259 -29 347Q-27 274 -132 308Q-84 265 -152 220Q-56 154 -46 4Z',silk)+p('M-29 18L-80 236 -23 180 -29 335 31 186 88 274 12 48 34 230Z','#cfc0e1','none')+p('M-45 27L51 21M-137 219Q-91 224 -93 285M86 278L53 243','none',violet,3)+p('M-136 221Q-88 186 -48 65Q-54 160 -92 195L-68 183Q-98 214 -109 260M17 50Q61 184 127 218Q72 203 34 154L54 181Z','#ffffffbe','none')+
 p('M-137 216Q-91 231 -89 279Q-53 269 -30 323Q23 254 100 298Q94 218 131 220M-70 206L-35 114M9 82Q50 176 96 222','none','#9f90b4',1.5)+jewel(0,33,1.25))
export const forearm=p('M20 280Q8 170 8 16L64 15Q90 154 83 278Q68 330 20 280Z',skin)+p('M12 90L71 77 82 261 18 278Z',silk)+rosette(49,211,.71)
export const drift=rep(13,i=>at(20+(i*173)%510,24+(i*101)%390,spark(0,0,i%3?.62:1.4)))
export const mirror=s=>g('translate(571 0) scale(-1 1)',s)
