// node examples/return-answer/build.mjs [--proof] from the checkout root.
// Rasterize the authored cels once. Open2D owns the exposures, wardrobe and film.
import { mkdirSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { spawnSync } from 'node:child_process'
import { createRequire } from 'node:module'
import { Project } from '../../projects/open2d.ts/packages/open-2d/dist/index.js'
import { svg, sky, backHair, head, gown, sleeve, wing, mirror, hand, drift, forearm } from './art.mjs'
const {Resvg}=createRequire(resolve('out/illustration/package.json'))('@resvg/resvg-js')
const output=resolve('examples/return-answer/output')
mkdirSync(output+'/cels',{recursive:true})
const project=Project.create({name:'回头应答 · 月汐',width:1920,height:1080,fps:24,durationFrames:192}).data
const stage=project.components[0]
const performer={id:'moon',durationFrames:192,fps:24,elements:[],layers:[],
    wardrobeSlots:[{slot:'top',order:30},{slot:'gloves',order:72}],
    defaultOutfit:{top:'dusk',gloves:null}}
project.components.push(performer)
function cel(id,width,height,art,x=0,y=0) {
    const source=svg(width,height,art)
    writeFileSync(output+'/cels/'+id+'.svg',source)
    const picture=new Resvg(source).render()
    const rgba=Array.from(picture.pixels)
    for(let j=3;j<rgba.length;j+=4)if(rgba[j] && rgba[j]!==255)
        for(let k=j-3;k<j;k++)rgba[k]=Math.min(255,Math.round(255*rgba[k]/rgba[j]))
    project.assets.push({id,width,height,rgba})
    return {kind:'bitmap',id,asset:id,width,height,x,y}
}
const tween=keys=>({keys:keys.map(([frame,x,y,rotation=0,scale=1])=>({frame,transform:{x,y,rotation,scale}}))})
function layer(c,order,element,keys,frames=Array(192).fill(element.id)){
    c.elements.push(element)
    c.layers.push({id:element.id+'-layer',order,frames,...(keys?{tween:tween(keys)}:{})})
}
layer(stage,0,cel('moonrise',1920,1080,sky()))
const breeze=(x,y,d)=>[[0,x,y],[55,x+d,y-7],[97,x,y-2],[151,x-d,y-9],[191,x,y]]
layer(performer,1,cel('wing-west',572,500,mirror(wing)),breeze(8,392,16))
layer(performer,2,cel('wing-east',572,500,wing),breeze(782,392,-16))
layer(performer,3,cel('tresses',740,1080,backHair),breeze(310,43,12))
const gowns=['dusk','pearl'].map((id,i)=>({id,slot:'top',element:cel('silk-'+id,712,780,gown(!i),324,350)}))
const lift=[[0,813,583],[52,804,569],[75,817,586],[114,816,578],[125,855,561],[136,935,492],[137,941,485],[145,987,408],[152,1006,392],[158,980,408],[163,995,430],[170,896,529],[181,821,590],[191,813,583]]
const bell={id:'bell',slot:'gloves',element:cel('bell-sleeve',350,355,sleeve)}
project.wardrobe.items=[...gowns,bell]
const faces=new Map()
const exposure=Array.from({length:192},(_,f)=>{
 const blink=Math.max(0,...[38,70,116,163].map(n=>Math.max(0,2-Math.floor(Math.abs(f-n)/2))))
 const turn=Math.min(1,Math.max(0,Math.floor((f-60)/3)/4),Math.max(0,Math.ceil((184-f)/3)/4))
 const voice=f>=80&&f<112?[1,2,2,1,0,1,2,1][Math.floor((f-80)/4)]:0
 const gaze=f>=52&&f<69?-7:0
 const id=['face',turn,blink,voice,gaze].join('-')
 if(!faces.has(id))faces.set(id,cel(id,470,464,head(turn,blink,voice,gaze)))
 return id
})
const [first,...rest]=faces.values()
layer(performer,50,first,[[0,445,46],[48,445,50],[71,438,55],[72,430,52],[90,424,40],[104,429,48],[125,428,44],[172,428,42],[191,445,46]],exposure)
performer.elements.push(...rest)
layer(performer,63,cel('forearm',105,320,forearm),lift.map(([f,x,y])=>{
    const deg=-Math.atan2(893-x,743-y)*180/Math.PI
    const k=Math.max(.42,Math.hypot(893-x,743-y)/277)
    return [f,x-40*k,y-5,deg,k]
}))
const greeting=cel('salute',183,280,hand(true))
performer.elements.push(greeting)
layer(performer,70,cel('hand',183,280,hand(false)),lift.map(([f,x,y])=>[f,x-90,y-150]),
    exposure.map((_,f)=>f>=132&&f<169?'salute':'hand'))
// Two matching exposures for the articulated cuff, with independent garment coverage.
const slot=performer.wardrobeSlots.pop()
const cuff={id:'cuff',fps:24,durationFrames:192,layers:[],elements:[],wardrobeSlots:[slot],defaultOutfit:{gloves:null}}
project.components.push(cuff)
layer(performer,72,{kind:'instance',id:'drape',component:'cuff',wardrobe:{assignments:{},keys:[{frame:137,assignments:{gloves:'bell'}}]}},lift.map(([f,x,y])=>[f,x-175,y+17]))
const role={kind:'instance',id:'answer',component:'moon',wardrobe:{assignments:{top:'dusk'},keys:[{frame:137,assignments:{top:'pearl'}}]}}
layer(stage,10,role,[[0,375,13],[48,318,0,0,1.08],[75,216,-13,0,1.23],[105,209,-8,0,1.24],[132,242,0,0,1.13],[152,268,4,0,1.08],[176,321,10,0,1.025],[191,375,13]])
layer(stage,20,cel('sparks',570,450,drift),[[0,198,570],[96,354,364],[191,535,182]])
stage.events=[{id:'answer',name:'answer',frame:80},{id:'dress',name:'dress',frame:137}]
writeFileSync(output+'/project.json',JSON.stringify(project))
function run(exe,args){
 const r=spawnSync(exe,args,{stdio:'inherit'})
 if(r.error)throw r.error
 if(r.status!==0)throw Error(exe+' exited '+r.status)
}
const proof=process.argv.includes('--proof')
run(resolve('target/release/examples/return_answer'),[output,...(proof?['--proof']:[])])
if(!proof){
 run('ffmpeg',['-loglevel','error','-y','-framerate','24','-i',output+'/frames/frame-%03d.png','-frames:v','192','-c:v','libx264','-pix_fmt','yuv420p','-crf','16','-movflags','+faststart',output+'/return-answer.mp4'])
 run('ffmpeg',['-loglevel','error','-y','-i',output+'/return-answer.mp4','-vf','scale=960:-2','-plays','0','-f','apng',output+'/return-answer.apng'])
 writeFileSync(output+'/play.html','<!doctype html><meta charset="utf-8"><title>回头应答 · 月汐</title><body style="margin:0;background:#10111c"><video style="width:100%;height:100vh" controls autoplay muted loop src="return-answer.mp4"></video>')
}
