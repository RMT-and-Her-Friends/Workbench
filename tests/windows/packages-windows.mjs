// A real, disposable WebView library. This test never starts an imported macro.
import {createMacroStore,macroFile,macroExchange} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {createServer} from 'node:net'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import path from 'node:path'
import os from 'node:os'
import {launch,until} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const temp=path.resolve(os.tmpdir())
const home=await mkdtemp(path.join(temp,'rmt-packages-'))
const library=path.join(createMacroStore(home),'library.json')
const logo=path.join(home,'sample.png')
const original={version:1,items:[
  {id:'folder',name:'日常',kind:'folder',parent:null},
  {id:'main',parent:'folder',kind:'macro',name:'订单',maxRunSeconds:120,
    triggers:[{id:'timer',enabled:true,kind:'interval',seconds:86400}],steps:[
      {id:'call',kind:'call',macroId:'sub',args:{}},
      {id:'image',kind:'target',scope:'desktop',locators:[{type:'image',args:{template_path:logo,scales:[0.75,1]}}]},
      {id:'write',kind:'variable',scope:'shared',name:'总计',op:'set',value:1}
    ]},
  {id:'sub',name:'核对',parent:null,kind:'macro',steps:[
    {id:'step',kind:'tool',plugin:'rmt-vision',server:'vision',rawName:'find_image',
      args:{template_path:logo,path:logo},disabled:true},
    {id:'answer',kind:'return',value:{$var:'共享.总计'}}
  ]},
  {id:'other',name:'其他',parent:null,kind:'macro',steps:[]}
]}
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const disk=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function choose(data){
  const input=el(role('macro-bundle'))
  await ui('(()=>{const f=new File(['+JSON.stringify(JSON.stringify(data))+'],"test.macro.json");const t=new DataTransfer();t.items.add(f);'+input+'.files=t.files;'+input+'.dispatchEvent(new Event("change"));return true})()')
  await wait(el(role('package-contents'))+'?.getClientRects().length')
}
async function exportSelection(id,include){
  if(id){
    await click((id==='folder'?'[data-folder-id="folder"]':'[data-macro-id="'+id+'"]')+' + '+role('macro-menu'))
    await click(role('macro-export-package'))
  }else await click(role('macro-export-all'))
  const box=el(role('package-image'))
  await wait(box+'?.getClientRects().length')
  assert.equal(await ui('document.querySelectorAll('+JSON.stringify(role('package-image'))+').length'),1)
  assert.equal(await ui(box+'.checked'),false)
  if(include)await click(role('package-image'))
  await click(role('action-confirm'))
  await wait(el('.ma-preview input[readonly]')+'?.value || '+el('.ma-preview>.ma-warning')+'?.textContent')
  const file=await ui(el('.ma-preview input[readonly]')+'?.value')
  assert.ok(file,await ui(el('#macro-pop')+'.textContent'))
  assert.equal(path.dirname(file),macroExchange(home,'exports'))
  await click(role('action-done'))
  return JSON.parse(await readFile(file,'utf8'))
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify(original))
  await writeFile(logo,Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=','base64'))
  app=await launch({home,port})
  const all=await exportSelection(null,false)
  assert.equal(all.items.length,4)
  assert.deepEqual(all.resources,[])
  assert.equal(all.items[1].steps[1].locators[0].args.template_path,logo)
  const folder=await exportSelection('folder',true)
  assert.equal(folder.items.length,3)
  assert.equal(folder.resources.length,1)
  assert.ok(!JSON.stringify(folder).includes('sample.png'))
  assert.equal(folder.items.find(i=>i.id==='main').triggers[0].enabled,false)
  if(!await ui('!!document.querySelector(\'[data-macro-id="main"]\')?.getClientRects().length'))
    await click('[data-folder-id="folder"]')
  const single=await exportSelection('main',false)
  assert.deepEqual(single.items.map(i=>i.id).sort(),['main','sub'])
  console.log('PASS macro, folder and full export include dependencies, one optional image and no live trigger')
  await choose(folder)
  assert.match(await ui(el('#macro-pop')+'.textContent'),/总计_导入/)
  await click(role('action-cancel'))
  assert.deepEqual(await disk(),original)
  const corrupt=structuredClone(folder)
  corrupt.resources[0].sha256='0'.repeat(64)
  await choose(corrupt)
  await click(role('action-confirm'))
  await wait(el('.ma-preview>.ma-warning')+'?.textContent.includes("校验")')
  await click(role('action-cancel'))
  assert.deepEqual(await disk(),original)
  assert.ok(!(await readdir(macroExchange(home))).includes('resources'))
  console.log('PASS preview cancellation and corrupt images leave both library and resources unchanged')
  await choose(folder)
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]") || '+el('.ma-preview>.ma-warning')+'?.textContent')
  assert.equal(await ui('!!document.querySelector("#macro-pop[open]")'),false,await ui(el('#macro-pop')+'.textContent'))
  await until('complete library transaction',async()=>(await disk()).items.length>4)
  const saved=await disk()
  assert.deepEqual(saved.items.slice(0,4),original.items)
  const extra=saved.items.slice(4)
  const main=extra.find(i=>i.name==='订单'),sub=extra.find(i=>i.name==='核对')
  if(app.denyNextReview)assert.deepEqual(app.reviews.map(r=>r.kind),['import'])
  const {rows:trust}=JSON.parse(await readFile(macroFile(home,'access.json'),'utf8'))
  for(const macro of [main,sub]){
    assert.equal(trust[macro.id].trusted,true)
    assert.equal(trust[macro.id].source,'导入')
  }
  assert.notEqual(sub.id,'sub')
  assert.equal(main.steps[0].macroId,sub.id)
  assert.equal(main.maxRunSeconds,120)
  assert.equal(main.triggers[0].enabled,false)
  assert.equal(main.steps[2].name,'总计_导入')
  assert.equal(sub.steps[1].value.$var,'共享.总计_导入')
  const installed=main.steps[1].locators[0].args.template_path
  assert.equal(sub.steps[0].args.path,installed)
  assert.equal(sub.steps[0].args.template_path,installed)
  assert.equal(path.dirname(path.dirname(installed)),macroExchange(home,'resources'))
  assert.equal((await readFile(installed)).toString('base64'),folder.resources[0].png)
  assert.ok((await readdir(macroFile(home,'versions'))).some(f=>f.includes('-bulk-')))
  await app.close()
  app=await launch({home,port})
  await wait('!'+el(role('macro-export-all'))+'.disabled')
  assert.deepEqual(await disk(),saved)
  console.log('PASS import, isolated names, restored image paths, history and persisted trigger state on restart')
}catch(error){
  if(app)console.error(await ui('document.querySelector("dialog[open]")?.innerText || document.body.innerText.slice(-500)').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),temp)
    assert.ok(path.basename(home).startsWith('rmt-packages-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
