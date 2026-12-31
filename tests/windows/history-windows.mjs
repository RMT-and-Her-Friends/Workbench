import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-history-'))
const library=path.join(createMacroStore(home),'library.json')
const items=[
  {kind:'macro',parent:null,id:'source',name:'设置数量',action:{enabled:true,inputs:[]},
    steps:[{id:'set',kind:'variable',scope:'macro',op:'set',name:'数量',value:1}]},
  {kind:'macro',parent:null,id:'caller',name:'订单',steps:[]}
]
const role=name=>'[data-role="'+name+'"]'
const row=id=>'[data-macro-id="'+id+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const card='[data-node-id="set"] '
const input=el(card+role('variable-value'))
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
const undo=()=>click(role('macro-undo'))
const redo=()=>click(role('macro-redo'))
async function select(id){
  await click(row(id))
  await wait(el(row(id))+'.ariaCurrent==="true"')
}
async function saved(){
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  return JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
}
const steps=async(id='source')=>(await saved()).find(m=>m.id===id).steps
async function send(method,params){
  const {error}=await app.main.send(method,params)
  assert.equal(error,undefined,JSON.stringify(error))
}
async function ctrl(letter){
  for(const type of ['rawKeyDown','keyUp'])await send('Input.dispatchKeyEvent',{
    type,modifiers:2,key:letter.toLowerCase(),code:'Key'+letter,windowsVirtualKeyCode:letter.charCodeAt(0)
  })
}
async function layout(){
  for(const width of [760,1042,1180]){
    await send('Emulation.setDeviceMetricsOverride',{width,height:600,deviceScaleFactor:1,mobile:false})
    await wait('innerWidth==='+width)
    const sizes=await ui(`(()=>{const bar=document.querySelector('.mc-toolbar')
      return [bar.scrollWidth,bar.clientWidth,bar.querySelector('.mc-title').clientWidth,
        ...[...bar.querySelectorAll('.mc-history button svg')].map(s=>s.getBoundingClientRect().width)]})()`)
    if(process.env.RMT_HISTORY_SHOTS){
      const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
      await writeFile(path.join(root,'target','history-'+width+'.png'),Buffer.from(result.data,'base64'))
    }
    assert.ok(sizes[0]<=sizes[1]+1&&sizes[2]>=36&&sizes[3]>0&&sizes[4]>0,width+' toolbar '+sizes)
  }
  await send('Emulation.clearDeviceMetricsOverride')
}
async function edit(){
  await select('source')
  await click(card+'button[title="复制步骤"]')
  const pair=await steps()
  if(process.env.RMT_HISTORY_SHOTS){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','history.png'),Buffer.from(result.data,'base64'))
  }
  assert.equal(pair.length,2)
  assert.notEqual(pair[0].id,pair[1].id)
  await undo()
  assert.deepEqual(await steps(),pair.slice(0,1))
  await redo()
  assert.deepEqual(await steps(),pair)
  await click(card+'button[title="删除步骤"]')
  assert.deepEqual(await steps(),pair.slice(1))
  await undo()
  assert.deepEqual(await steps(),pair)
  console.log('PASS copy and delete after autosave, including stable step IDs')
  await click(card+'button[title="下移"]')
  await click(card+'button[title="禁用步骤"]')
  assert.equal((await steps())[1].disabled,true)
  await undo()
  assert.deepEqual(await steps(),[pair[1],pair[0]])
  await undo()
  assert.deepEqual(await steps(),pair)
  console.log('PASS move and disable undo separately')

  const toggle=el(card+role('macro-expand'))
  if(!await ui(toggle+'.ariaExpanded==="true"'))await click(card+role('macro-expand'))
  await ui(input+'.focus();'+input+'.setSelectionRange(1,1);true')
  await send('Input.insertText',{text:'2'})
  await wait(input+'.value==="12"')
  await ctrl('Z')
  await wait(input+'?.value==="1" && document.activeElement==='+input)
  assert.deepEqual(await steps(),pair)
  for(const text of '345')await send('Input.insertText',{text})
  await wait(input+'.value==="1345"')
  // Moving focus ends a single typing session. Save without clicking Save.
  await ui(toggle+'.focus();true')
  assert.equal((await steps())[0].value,1345)
  assert.equal(await ui(el(role('macro-redo'))+'.disabled'),true)
  await ctrl('Z')
  assert.deepEqual(await steps(),pair)
  await ui(toggle+'.focus();true')
  await ctrl('Y')
  assert.equal((await steps())[0].value,1345)
  console.log('PASS native input undo, grouped typing, discarded redo branch and Ctrl+Z/Y after autosave')
}
async function expand(){
  await select('caller')
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),true)
  await click(role('macro-add'))
  await click('.ms-results .ms-action[data-custom-action="source"]')
  const call=await steps('caller')
  assert.equal(call[0].macroId,'source')
  await undo()
  assert.deepEqual(await steps('caller'),[])
  await redo()
  assert.deepEqual(await steps('caller'),call)
  if(!await ui('!!'+el(role('call-expand'))))await click(role('macro-expand'))
  await click(role('call-expand'))
  const expanded=await steps('caller')
  assert.equal(expanded[0].kind,'inline')
  await undo()
  assert.deepEqual(await steps('caller'),call)
  await select('source')
  await undo()
  assert.equal((await steps())[0].value,1)
  await select('caller')
  await redo()
  assert.deepEqual(await steps('caller'),expanded)
  console.log('PASS add, expand and independent undo/redo across macros')
}
async function extract(){
  await select('source')
  const original=await steps()
  await click(row('source')+' + '+role('macro-menu'))
  await click(role('macro-extract'))
  await click('input[data-step="set"]')
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const after=await saved()
  const id=after.find(m=>m.id==='source').steps[0].macroId
  assert.ok(after.find(m=>m.id===id)?.action.enabled && !items.some(m=>m.id===id))
  await undo()
  const before=await saved()
  assert.deepEqual(before.find(m=>m.id==='source').steps,original)
  assert.ok(!before.some(m=>m.id===id))
  await redo()
  assert.deepEqual(await saved(),after)
  console.log('PASS extract, remove unreferenced action on undo and restore it on redo')
  await select('caller')
  await click(role('macro-add'))
  await click('.ms-results .ms-action[data-custom-action="'+id+'"]')
  const called=await steps('caller')
  assert.equal(called.at(-1).macroId,id)
  await undo()
  await select('source')
  await undo()
  assert.deepEqual(await steps(),original)
  assert.ok((await saved()).some(m=>m.id===id))
  await select('caller')
  await redo()
  assert.deepEqual(await steps('caller'),called)
  console.log('PASS an independent redo keeps the extracted action available')
}
async function recovery(){
  const before=await saved()
  await click(row('source')+' + '+role('macro-menu'))
  await click(role('macro-delete'))
  await click(role('macro-delete-ok'))
  await wait('!'+el(row('source')))
  assert.deepEqual(await saved(),before.filter(i=>i.id!=='source'))
  const openDeletion=async()=>{
    await click(role('macro-versions'))
    await click(role('macro-version')+'[data-reason=delete]')
  }
  await click(role('macro-new'))
  const added=await ui('document.querySelector("[data-macro-id][aria-current=true]").dataset.macroId')
  await saved()
  await openDeletion()
  await click(role('macro-recover-item')+'[data-item=source]')
  await click(role('macro-restore-ok'))
  await wait(el(row('source'))+'?.ariaCurrent==="true"')
  const restored=await saved()
  assert.ok(restored.some(i=>i.id===added))
  assert.deepEqual(restored.find(i=>i.id==='source'),before.find(i=>i.id==='source'))
  await openDeletion()
  await click(role('macro-recover-all'))
  await click(role('macro-restore-ok'))
  await wait('!'+el(row(added)))
  assert.deepEqual(await saved(),before)
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),true)
  console.log('PASS recover one deleted macro, preserve later edits, then restore the full version')

  await app.close()
  app=undefined
  await writeFile(macroFile(home,'library.json'),'broken test library')
  app=await launch({home,port})
  await openDeletion()
  await click(role('macro-recover-all'))
  await click(role('macro-restore-ok'))
  await wait(el(row('source'))+'?.getClientRects().length')
  assert.deepEqual(await saved(),before)
  const dir=path.dirname(macroFile(home,'library.json'))
  const damaged=(await readdir(dir)).find(name=>name.startsWith('library-damaged-'))
  assert.equal(await readFile(path.join(dir,damaged),'utf8'),'broken test library')
  console.log('PASS damaged library recovery retains original file')
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await send('Emulation.setFocusEmulationEnabled',{enabled:true})
  await edit()
  await expand()
  await layout()
  await extract()
  await recovery()
}catch(error){
  if(app)console.error(await ui('[document.querySelector("dialog[open]")?.innerText,document.querySelector(".mc-toolbar")?.innerText,document.querySelector(".toast")?.textContent]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-history-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
