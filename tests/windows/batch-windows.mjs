import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-batch-'))
const library=path.join(createMacroStore(home),'library.json')
const set=(id,name)=>({id,kind:'variable',scope:'macro',name,op:'set',value:12})
const items=[
  {kind:'macro',parent:null,id:'source',name:'批量编辑',steps:[
    set('a','数量'),set('b','价格'),
    {id:'branch',kind:'if',left:'宏.数量',op:'eq',right:12,then:[set('yes','结果')],else:[set('no','结果')]},
    set('c','备注'),set('d','总数')]},
  {kind:'macro',parent:null,id:'target',name:'粘贴目标',steps:[set('t','序号')]}
]
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const role=name=>'[data-role="'+name+'"]'
const batch=name=>role('batch-'+name)
const toggle=id=>'[data-node-id="'+id+'"] '+role('macro-expand')
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function send(method,params){
  const {error,result}=await app.main.send(method,params)
  assert.equal(error,undefined,JSON.stringify(error))
  return result
}
async function click(selector,modifier){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.focus();'+target+'.dispatchEvent(new MouseEvent("click",{bubbles:true,cancelable:true,'+
    (modifier?modifier+'Key:true':'')+'}));true')
}
async function select(id){
  const row='[data-macro-id="'+id+'"]'
  await click(row)
  await wait(el(row)+'.ariaCurrent==="true"')
}
async function key(letter){
  const plain={Escape:27,Delete:46}[letter]
  for(const type of ['rawKeyDown','keyUp'])await send('Input.dispatchKeyEvent',{
    type,modifiers:plain?0:2,key:plain?letter:letter.toLowerCase(),code:plain?letter:'Key'+letter,
    windowsVirtualKeyCode:plain??letter.charCodeAt(0)
  })
}
async function selected(...ids){
  assert.deepEqual(await ui('[...document.querySelectorAll(".mc-card[data-selected=true]")].map(n=>n.dataset.nodeId)'),ids)
}
async function steps(id='source'){
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  return JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items.find(m=>m.id===id).steps
}
async function range(first,last){
  await key('Escape')
  await click(toggle(first),'ctrl')
  await click(toggle(last),'shift')
}
async function layout(){
  await send('Emulation.setDeviceMetricsOverride',{width:760,height:600,deviceScaleFactor:1,mobile:false})
  const bar=el(batch('bar'))
  await wait('innerWidth===760 && '+bar+'?.clientWidth')
  assert.ok(await ui(bar+'.scrollWidth<='+bar+'.clientWidth+1'),'batch bar overflows at 760px')
  if(process.env.RMT_BATCH_SHOTS==='1'){
    const {data}=await send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','batch-small.png'),Buffer.from(data,'base64'))
  }
  await send('Emulation.clearDeviceMetricsOverride')
  if(process.env.RMT_BATCH_SHOTS==='1'){
    const {data}=await send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','batch.png'),Buffer.from(data,'base64'))
  }
}
async function edit(){
  await select('source')
  const original=await steps()
  const [a,b,branch,c,d]=original
  if(!await ui(el(toggle('a'))+'.ariaExpanded==="true"'))await click(toggle('a'))
  const input=el('[data-node-id="a"] '+role('variable-value'))
  await ui(input+'.focus();'+input+'.setSelectionRange(1,1);true')
  await key('A')
  await selected()
  assert.deepEqual(await ui('['+input+'.selectionStart,'+input+'.selectionEnd]'),[0,2])
  // Synthetic events check interception without changing the system clipboard.
  assert.ok(await ui('["c","x","v"].every(key=>'+input+'.dispatchEvent(new KeyboardEvent("keydown",{key,ctrlKey:true,bubbles:true,cancelable:true})))'))
  await ui(el(toggle('a'))+'.focus();true')
  await key('A')
  await selected('a','b','branch','c','d')
  await key('Escape')
  await selected()
  await click(toggle('a'),'ctrl')
  await click(toggle('c'),'ctrl')
  await selected('a','c')
  assert.equal(await ui(el(batch('extract'))+'.disabled'),true)
  await click(batch('clear'))
  await selected()
  await range('a','branch')
  await selected('a','b','branch')
  await layout()
  await key('C')
  await select('target')
  await selected()
  await key('V')
  const pasted=await steps('target')
  const [t,first,second,copy]=pasted
  assert.equal(t.id,'t')
  assert.equal(pasted.length,4)
  assert.deepEqual([first.name,second.name,copy.kind,copy.then[0].name,copy.else[0].name],['数量','价格','if','结果','结果'])
  const ids=[...original,branch.then[0],branch.else[0],...pasted,copy.then[0],copy.else[0]].map(n=>n.id)
  assert.ok(ids.every(Boolean)&&new Set(ids).size===ids.length)
  await key('Z')
  assert.deepEqual(await steps('target'),[t])
  await key('Y')
  assert.deepEqual(await steps('target'),pasted)
  console.log('PASS selection, input focus, cross-macro paste, nested IDs and single undo/redo')

  await select('source')
  await range('c','d')
  await key('X')
  assert.deepEqual(await steps(),[a,b,branch])
  await range('a','b')
  await key('V')
  assert.deepEqual((await steps()).map(n=>n.name??n.kind),['数量','价格','备注','总数','if'])
  await key('Z')
  assert.deepEqual(await steps(),[a,b,branch])
  await key('Z')
  assert.deepEqual(await steps(),original)
  await range('c','d')
  await click(batch('up'))
  assert.deepEqual(await steps(),[a,b,c,d,branch])
  await range('c','d')
  await click(batch('down'))
  assert.deepEqual(await steps(),original)
  await range('c','d')
  await click(batch('disable'))
  assert.deepEqual((await steps()).map(n=>!!n.disabled),[false,false,false,true,true])
  await range('c','d')
  await click(batch('enable'))
  assert.ok((await steps()).every(n=>!n.disabled))
  await range('c','d')
  await click(batch('duplicate'))
  assert.deepEqual((await steps()).slice(3).map(n=>n.name),['备注','总数','备注','总数'])
  await key('Z')
  const before=await steps()
  assert.equal(before.length,5)
  await range('c','d')
  await click(batch('delete'))
  assert.deepEqual(await steps(),[a,b,branch])
  await key('Z')
  assert.deepEqual(await steps(),before)
  await range('c','d')
  await click(batch('extract'))
  await wait(el('#macro-pop[open] input[data-step]')+'!==null')
  assert.deepEqual(await ui('[...document.querySelectorAll("#macro-pop input[data-step]:checked")].map(n=>n.dataset.step)'),['c','d'])
  await click('#macro-pop '+role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  assert.equal((await steps())[3].kind,'call')
  await key('Z')
  assert.deepEqual(await steps(),before)
  console.log('PASS cut, paste after selection, move, disable, enable, duplicate, delete and extraction range')
}
async function nested(){
  const before=await steps()
  await click('[data-node-id="yes"] .mc-seq')
  await click('[data-node-id="no"] .mc-seq')
  await selected('yes','no')
  await click(batch('duplicate'))
  const duplicated=(await steps())[2]
  assert.equal(duplicated.then.length,2)
  assert.equal(duplicated.else.length,2)
  await key('Z')
  assert.deepEqual(await steps(),before)
  await range('c','d')
  const target='[data-branch=then] > .mc-list > '+role('macro-branch-add')
  await ui(`(()=>{
    const dataTransfer=new DataTransfer()
    function drag(selector,event){
      document.querySelector(selector).dispatchEvent(new DragEvent(event,{dataTransfer,bubbles:true,cancelable:true}))
    }
    drag('[data-node-id=c] .mc-grip','dragstart')
    drag('${target}','dragover')
    drag('${target}','drop')
    return true
  })()`)
  assert.deepEqual((await steps())[2].then.map(n=>n.id),['yes','c','d'])
  await key('Z')
  assert.deepEqual(await steps(),before)
  await click(toggle('branch'),'ctrl')
  await key('C')
  await select('target')
  await click('[data-node-id=t] .mc-seq')
  await key('V')
  await wait(el(role('paste-warnings'))+'?.innerText.includes("宏.数量")')
  assert.equal((await steps('target'))[1].left,'宏.数量')
  await key('Z')
  await select('source')
  await click('[data-branch=else] > .mc-caption '+batch('append'))
  assert.equal((await steps())[2].else[1].kind,'if')
  await key('Z')
  assert.deepEqual(await steps(),before)
  console.log('PASS branch-local duplicates, drag, variable warnings and paste to a chosen branch')
}
async function crossCut(){
  const source=await steps(),target=await steps('target')
  await key('A')
  await key('Delete')
  assert.deepEqual(await steps(),[])
  await key('Z')
  assert.deepEqual(await steps(),source)
  await range('c','d')
  await click(batch('cut'))
  assert.deepEqual(await steps(),source.slice(0,3))
  await select('target')
  await key('V')
  const pasted=await steps('target')
  assert.deepEqual(pasted.slice(-2).map(s=>s.name),['备注','总数'])
  await select('source')
  await key('Z')
  assert.deepEqual(await steps(),source)
  assert.deepEqual(await steps('target'),pasted)
  await select('target')
  await key('Z')
  assert.deepEqual(await steps('target'),target)
  console.log('PASS Delete shortcut and independent undo after cutting across macros')
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await send('Emulation.setFocusEmulationEnabled',{enabled:true})
  await edit()
  await nested()
  await crossCut()
}catch(error){
  if(app)console.error(await ui('[document.querySelector("dialog[open]")?.innerText,document.querySelector(".mc-batch")?.innerText,document.querySelector(".toast")?.textContent]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-batch-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
