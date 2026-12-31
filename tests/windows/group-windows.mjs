// Real WebView and workers, isolated library, arithmetic only.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-group-'))
const library=path.join(createMacroStore(home),'library.json')
const amount=(id,op,value)=>({id,kind:'variable',scope:'local',name:'金额',op,value})
const items=[{kind:'macro',parent:null,id:'order',name:'计算订单金额',steps:[
  amount('start','set',40),amount('fee','add',5),amount('discount','subtract',3),
  {id:'result',kind:'return',value:{$var:'局部.金额'}}
]},{kind:'macro',parent:null,id:'export',name:'封装演示',steps:[
  {kind:'group',id:'group',title:'结算',note:'计算后返回',body:[
    {kind:'comment',id:'label',note:'含运费'},amount('net','set',42)]},
  {id:'end',kind:'return',value:42}
]},{kind:'macro',parent:null,id:'empty',name:'空分组',steps:[
  {kind:'group',id:'emptyGroup',title:'仅说明',body:[{kind:'comment',id:'line',note:'示例'}]}
]}]
const role=name=>'[data-role="'+name+'"]'
const card=id=>'[data-node-id="'+id+'"]'
const toggle=id=>card(id)+' '+role('macro-expand')
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function send(method,params){
  const {error,result}=await app.main.send(method,params)
  assert.equal(error,undefined,JSON.stringify(error))
  return result
}
async function click(selector,ctrl=false){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.focus();'+target+'.dispatchEvent(new MouseEvent("click",{bubbles:true,cancelable:true,ctrlKey:'+ctrl+'}));true')
}
async function ctrl(letter,shift=false){
  for(const type of ['rawKeyDown','keyUp'])await send('Input.dispatchKeyEvent',{
    type,modifiers:shift?10:2,key:shift?letter:letter.toLowerCase(),code:'Key'+letter,windowsVirtualKeyCode:letter.charCodeAt(0)
  })
}
async function saved(){
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  return JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].steps
}
async function group(first,last){
  await ui('document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}));true')
  await click(toggle(first),true)
  await click(toggle(last),true)
  await ctrl('G')
  await wait('!!document.querySelector(".mc-card[data-kind=group][data-selected=true]")')
  return saved()
}
async function fill(selector,value,save){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
  await click(save)
  await wait('!document.querySelector("dialog[open]")')
}
const note=value=>fill('#macro-pop textarea'+role('note-text'),value,'#macro-pop '+role('note-save'))
async function run(expected,debug=false){
  await ui('window.done=null;window.visited=[];true')
  await click(role(debug?'macro-debug':'macro-run'))
  if(debug){
    await wait(el(card('discount')+'[data-debug-paused=true]')+'?.getClientRects().length')
    await click(role('macro-debug-continue'))
  }
  const done=await wait('window.done')
  assert.equal(done.returned,true,JSON.stringify(done))
  assert.equal(JSON.parse(done.returnValue),expected)
  return ui('[...new Set(window.visited)]')
}
async function check(){
  await click('[data-macro-id=order]')
  await wait(el(card('start'))+'?.getClientRects().length')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.step',({detail})=>window.visited.push(detail.nodeId))
    runtimeEvents.addEventListener('macro.done',({detail})=>window.done=detail)
  })`)
  const before=await saved(),visited=await run(42)
  const grouped=await group('fee','discount'),g=grouped[1]
  assert.equal(g.kind,'group')
  assert.equal(g.title,'分组')
  assert.deepEqual(g.body,before.slice(1,3))
  assert.ok(await ui(el(card('fee'))+'.getClientRects().length'))
  await ctrl('G',true)
  assert.deepEqual(await saved(),before)
  await ctrl('Z')
  assert.deepEqual(await saved(),grouped)
  await ctrl('Y')
  assert.deepEqual(await saved(),before)
  await ctrl('Z')
  assert.deepEqual(await saved(),grouped)
  await click(card(g.id)+' '+role('group-rename'))
  await fill('#action input','运费与优惠','#action .primary')
  await click(card(g.id)+' '+role('step-note'))
  await note('先计算运费，再扣减优惠')
  await click(card('fee')+' '+role('step-note'))
  await note('固定运费')
  const edited=(await saved())[1]
  assert.equal(edited.title,'运费与优惠')
  assert.equal(edited.note,'先计算运费，再扣减优惠')
  assert.equal(edited.body[0].note,'固定运费')
  console.log('PASS group, ungroup, undo/redo, title and step notes')

  await click(role('macro-add'))
  await click('[data-macro-tool=comment]')
  await note('结算前核对金额')
  const comment=(await saved()).at(-1)
  assert.equal(comment.kind,'comment')
  assert.equal(comment.note,'结算前核对金额')
  await click(card(comment.id)+' button[title="上移"]')
  await click(card('discount')+' '+role('macro-breakpoint'))
  const outer=(await group(g.id,comment.id))[1]
  assert.deepEqual(outer.body.map(n=>n.id),[g.id,comment.id])
  if(process.env.RMT_GROUP_SHOTS==='1'){
    const {data}=await send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','group.png'),Buffer.from(data,'base64'))
  }
  await send('Emulation.setDeviceMetricsOverride',{width:760,height:600,deviceScaleFactor:1,mobile:false})
  await wait('innerWidth===760')
  await ui(el(toggle(g.id))+'.focus();true')
  if(process.env.RMT_GROUP_SHOTS==='1'){
    const {data}=await send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','group-small.png'),Buffer.from(data,'base64'))
  }
  assert.ok(await ui('[...document.querySelectorAll(".mc-head,.mc-canvas")].every(n=>n.scrollWidth<=n.clientWidth+1)'))
  await send('Emulation.clearDeviceMetricsOverride')
  await click(toggle(g.id))
  assert.equal(await ui(el(card('fee'))+'.getClientRects().length'),0)
  await click(toggle(g.id))
  assert.ok(await ui(el(card('fee'))+'.getClientRects().length'))
  await click(toggle(outer.id))
  assert.equal(await ui(el(card('discount'))+'.getClientRects().length'),0)
  assert.deepEqual(await run(42,true),visited)
  await click(card(outer.id)+' button[title="禁用步骤"]')
  assert.equal((await saved())[1].disabled,true)
  assert.deepEqual(await run(40),['start','result'])
  await click(card(outer.id)+' button[title="启用步骤"]')
  assert.deepEqual(await run(42),visited)
  await click(card(outer.id)+' '+role('group-extract'))
  await wait(el('#macro-pop[open] input[data-step]')+'!==null')
  assert.deepEqual(await ui('[...document.querySelectorAll("#macro-pop input[data-step]:checked")].map(n=>n.dataset.step)'),[outer.id])
  await click('#macro-pop '+role('action-cancel'))
  console.log('PASS nested groups, silent comments, local scope, breakpoint reveal, disable and extraction selection')
  await click('[data-macro-id=empty]')
  assert.equal(await ui(el(role('macro-run'))+'.disabled'),true)
  await click('[data-macro-id=export]')
  await click(card('group')+' '+role('group-extract'))
  await click('#macro-pop '+role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const data=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
  const call=data.find(m=>m.id==='export').steps[0]
  assert.equal(call.kind,'call')
  assert.deepEqual(data.find(m=>m.id===call.macroId).steps[0],items[1].steps[0])
  await run(42)
  console.log('PASS empty groups cannot run; grouped action extraction preserves notes, comments and execution')
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await send('Emulation.setFocusEmulationEnabled',{enabled:true})
  await check()
}catch(error){
  if(app)console.error(await ui('[document.querySelector("dialog[open]")?.innerText,document.querySelector(".toast")?.textContent,document.querySelector("[data-role=macro-status]")?.innerText,window.visited,window.done]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-group-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
