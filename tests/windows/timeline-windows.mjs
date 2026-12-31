// Isolated WebView2. Never start a recording or execute a macro.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue,until,macroModule} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-timeline-'))
const library=path.join(createMacroStore(home),'library.json')
const wait=(id,milliseconds)=>({kind:'tool',id,plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds}})
const key={id:'key',kind:'tool',plugin:'rmt-input',server:'input',rawName:'press_key',args:{mode:'foreground',key:'F2',hold_ms:60}}
const track={id:'track',kind:'tool',plugin:'rmt-input',server:'input',rawName:'screen_track',args:{events:[
  {at_ms:0,action:'button_down',button:'left',x:-350,y:0},
  {at_ms:25,action:'move',x:-200,y:50},
  {at_ms:70,action:'button_up',button:'left',x:50,y:20}
]}}
const initial=[wait('gap',100),track,{kind:'if',id:'choice',left:'宏.结果',op:'eq',right:true,
  then:[key],else:[wait('bound',{$var:'宏.间隔'})]}]
const role=name=>'[data-role="'+name+'"]'
const field=name=>role('timeline-'+name)
const row=id=>field('row')+'[data-step-id="'+id+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
let app
const ui=expr=>app.main.eval(expr)
async function click(s){
  await app.main.wait(el(s)+'?.getClientRects().length && !'+el(s)+'.disabled')
  await ui(el(s)+'.click();true')
}
const value=(name,v)=>setValue(app.main,field(name),String(v),name==='event'?'change':'input')
const saved=async ms=>until('timeline saved',async()=>{
  const {steps}=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0]
  if(steps[0].args.milliseconds===ms)return steps
})
async function open(){
  await click(role('macro-timeline'))
  await app.main.wait(el('#macro-timeline')+'?.open')
}
async function editor(){
  await click('[data-macro-id=demo]')
  await open()
  assert.equal(await ui(el(field('apply'))+'.disabled'),true)
  await value('milliseconds',500)
  await click(field('cancel'))
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),true)
  await open()
  assert.equal(await ui(el(field('milliseconds'))+'.value'),'100')
  await value('slide-milliseconds',125)
  await click(row('track'))
  assert.equal(await ui(el(field('at_ms'))+'.disabled'),true)
  assert.equal(await ui('document.querySelectorAll(".tl-path circle").length'),3)
  await value('event',1)
  await value('at_ms',71)
  assert.equal(await ui(el(field('apply'))+'.disabled'),true)
  await value('at_ms',50)
  await value('x',-128)
  assert.equal(await ui(el(field('apply'))+'.disabled'),false)
  assert.equal(await ui(el('.tl-path .current title')+'.textContent'),'(-128, 50)')
  for(const width of [760,1100]){
    await app.main.send('Emulation.setDeviceMetricsOverride',{width,height:600,deviceScaleFactor:1,mobile:false})
    await app.main.wait('innerWidth==='+width)
    assert.ok(await ui('[...document.querySelectorAll("#macro-timeline,.tl-list,.tl-panel")].every(el=>el.scrollWidth<=el.clientWidth+1)'))
    if(process.env.RMT_TIMELINE_SHOTS){
      const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
      await writeFile(path.join(root,'target','timeline-'+width+'.png'),Buffer.from(result.data,'base64'))
    }
  }
  await app.main.send('Emulation.clearDeviceMetricsOverride')
  await click(row('bound'))
  assert.match(await ui(el(row('bound'))+'.textContent'),/动态/)
  assert.equal(await ui('!!'+el(field('milliseconds'))),false)
  await click(row('key'))
  await value('hold_ms',240)
  await click(field('apply'))
  const expected=structuredClone(initial)
  expected[0].args.milliseconds=125
  Object.assign(expected[1].args.events[1],{x:-128,at_ms:50})
  expected[2].then[0].args.hold_ms=240
  assert.deepEqual(await saved(125),expected)
  await click(role('macro-undo'))
  assert.deepEqual(await saved(100),initial)
  await click(role('macro-redo'))
  assert.deepEqual(await saved(125),expected)
  console.log('PASS timeline cancellation, bounds, branch bindings, trajectory, layout, single undo and redo')
}
async function openPreview(){
  // Feed deterministic proposals into the normal preview after setup.
  await click(role('macro-record'))
  await app.main.wait(el(role('record-window'))+'?.value==="foreground"')
  return ui(`Promise.all([${macroModule('record.js')},${macroModule('steps.js')}]).then(([{preview},{recordingTools,toolNode}])=>{
    const d=document.querySelector('#macro-record')
    d.classList.add('mr-preview')
    let serial=0
    const discard=d.querySelector('[data-role=record-discard]')
    const events=${JSON.stringify([key,track])}.map(({rawName,args},i)=>{
      const spec=recordingTools().find(t=>t.plugin==='rmt-input'&&t.server==='input'&&t.rawName===rawName)
      const step=toolNode(spec,'draft')
      step.args=args
      if(!i)step.args.window_id={$window:{process:'edit.exe',titleContains:'草稿'}}
      return {selected:true,gapMs:i?80:0,variants:[{step,source:i?'screen':'input',label:spec.title}]}
    })
    window.timelineResult=null
    const dispose=preview({body:d.querySelector('.mr-body'),footer:d.querySelector('footer'),discard,
      draft:{warnings:[],events},uuid:()=>'demo-'+(++serial),names:[],
      insert(nodes){window.timelineResult=nodes;dispose();discard.click()}})
    return events[0].variants[0].step
  })`)
}
async function recording(){
  await openPreview()
  await click(role('record-timeline'))
  await value('hold_ms',200)
  await click(field('cancel'))
  await click(role('record-timeline'))
  assert.equal(await ui(el(field('hold_ms'))+'.value'),'60')
  await click('.tl-row:nth-child(2)')
  await value('milliseconds',180)
  await click(field('apply'))
  const result=await ui('window.timelineResult')
  assert.deepEqual(result.map(n=>n.rawName),['press_key','wait','screen_track'])
  assert.equal(result[1].args.milliseconds,180)
  assert.deepEqual(result[2].args,track.args)
  assert.equal(await ui('!!document.querySelector("dialog[open]")'),false)
  console.log('PASS recording preview opens the same timeline and inserts only confirmed changes')
}
async function background(){
  const original=await openPreview()
  const route=value=>setValue(app.main,role('record-playback'),value,'change')
  const checks=()=>ui('[...document.querySelectorAll("[data-role=record-selected]")].map(el=>[el.checked,el.disabled])')
  const summary=()=>ui('document.querySelector(".mr-event .mr-summary").textContent')
  const first=await summary()
  assert.equal(original.args.mode,'foreground')
  await route('background')
  assert.deepEqual(await checks(),[[true,false],[false,true]])
  assert.match(await summary(),/后台/)
  await route('original')
  assert.deepEqual(await checks(),[[true,false],[true,false]])
  assert.equal(await summary(),first)
  await route('background')
  await click(role('record-insert'))
  const result=await ui('window.timelineResult')
  assert.equal(result.length,1)
  assert.equal(result[0].rawName,'press_key')
  assert.equal(result[0].definition,original.definition)
  assert.deepEqual(result[0].args,{...original.args,mode:'background',backend:'window_message'})
  console.log('PASS background playback excludes screen input, restores selections and inserts only the targeted message action')
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items:[{kind:'macro',id:'demo',name:'测试时间轴',parent:null,steps:initial}]}))
  app=await launch({home,port})
  await editor()
  await recording()
  await background()
}catch(error){
  if(app)console.error(await ui('document.querySelector("dialog[open]")?.innerText').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-timeline-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
