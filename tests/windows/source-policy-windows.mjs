import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import {policySource,trustFixtureMacro} from '../helpers/windows.mjs'
// 使用宏工作区的权限对话框、计时器和真实工具，核对各来源的独立设置。
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,reviewShot,setValue} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-source-policy-'))
const sample=path.join(home,'sample-b.txt'), file=path.join(home,'plugins.permissions.json')
const library=path.join(createMacroStore(home),'library.json')
const step={kind:'tool',id:'read',plugin:'rmt-files',server:'files',rawName:'read_file',args:{path:sample}}
const child={kind:'macro',id:'child',name:'本机读取乙',steps:[step]}
const parent={kind:'macro',id:'parent',name:'定时核对乙',
  steps:[{kind:'call',id:'invoke',macroId:child.id,args:{}}],
  triggers:[{kind:'interval',id:'timer',seconds:600,enabled:true}]}
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const read='.security '+role('tool-policy')+'[data-tool="read_file"]'
const plugin='.security '+role('plugin-policy')+'[data-plugin="rmt-files"]'
const migration=role('policy-migration')+'[open]'
let app,page
const ui=expression=>page.eval(expression)
const wait=expression=>page.wait(expression)
const catalog=()=>app.main.eval("import('./protocol.js').then(({request})=>request('tools.catalog'))")
const policy=async()=>(await catalog()).tools.find(t=>t.name==='read_file')
async function source(set){
  const id=set==='global'?set:await policySource(app.main,'macro',set)
  await click('.security button[data-tab="'+id+'"]')
  await wait(el(read)+'?.dataset.source==='+JSON.stringify(id))
}
async function click(selector){
  const node=el(selector)
  await wait(node+'?.getClientRects().length && !'+node+'.disabled && !'+node+'.closest("[inert]")')
  await ui(node+'.click();true')
}
async function start(items,initial=false){
  if(app)await app.close()
  if(items)await writeFile(initial?library:macroFile(home,'library.json'),JSON.stringify({version:1,items}))
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await wait(el(role('home-macro-new'))+'?.disabled===false')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.policyTrace={steps:[],done:[]}
    runtimeEvents.addEventListener('macro.step',({detail:{step,result}})=>policyTrace.steps.push({step,result}))
    runtimeEvents.addEventListener('macro.done',({detail})=>policyTrace.done.push(detail))
  })`)
}
async function change(selector,value){
  const target=el(selector)
  await wait(target+' && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.dataset.old="true";true')
  await setValue(page,selector,value,'change')
  await wait('!'+el(role('tool-refresh'))+'.disabled && '+target+'?.value==="'+value+'" && !'+target+'.dataset.old')
}
async function run(asks){
  await trustFixtureMacro(ui,'child')
  await click('[data-macro-id="child"]')
  await ui('policyTrace.steps=[];policyTrace.done=[];true')
  await click(role('macro-run'))
  await wait('policyTrace.done.length || '+el(role('macro-once'))+'?.getClientRects().length')
  assert.equal(await ui('!!'+el(role('macro-once'))+'?.getClientRects().length'),asks)
  if(asks)await click(role('macro-once'))
  const end=await wait('policyTrace.done[0]')
  assert.ok(!end.error && !end.cancelled,JSON.stringify(end))
  assert.ok(await ui('JSON.stringify(policyTrace.steps).includes("合成样本乙")'))
}
try{
  await mkdir(path.dirname(library))
  await writeFile(sample,'合成样本乙')
  await start([child],true)
  const files=(await catalog()).plugins.find(p=>p.name==='rmt-files')
  const before=await policy()
  await click(role('security'))
  await source('interactive')
  await change(read,'approve')
  if(app.denyNextReview){
    const source=(await catalog()).policyDomains.find(d=>d.service==='macro'&&d.set==='interactive')
    const review=app.reviews.findLast(r=>r.kind==='policy')
    assert.ok(review.text.includes(source.caller)&&review.text.includes(source.callerStamp))
  }
  await source('automation')
  assert.equal(await ui(el(read)+'.value'),'inherit')
  await change(read,'approve')
  await source('interactive')
  assert.equal(await ui(el(read)+'.value'),'approve')
  await change(read,'prompt')
  await click(role('security-done'))
  await run(false)
  await start()
  await run(false)
  await click(role('security'))
  await source('interactive')
  assert.equal(await ui(el(read)+'.value'),'prompt')
  await source('automation')
  assert.equal(await ui(el(read)+'.value'),'approve')
  await change(read,'inherit')
  await click(role('security-done'))
  await run(false)
  await click(role('security'))
  await source('automation')
  await change(read,'prompt')
  await click(role('security-done'))
  await run(true)
  await click(role('security'))
  await source('automation')
  await change(read,'inherit')
  await click(role('security-done'))
  console.log('PASS source isolation, explicit macro permission, restart and single-source revocation')

  await click(role('security'))
  await source('automation')
  await reviewShot(app,'source-policy-macro')
  await change(plugin,'approve')
  assert.equal((await policy()).policies[await policySource(app.main)].approval,false)
  await source('global')
  await change(read,'deny')
  assert.ok(Object.values((await policy()).policies).every(p=>p.blocked))
  await source('automation')
  assert.ok(await ui(el(read)+'.disabled'))
  await source('global')
  await change(read,'inherit')
  await change(plugin,'deny')
  assert.ok(Object.values((await policy()).policies).every(p=>p.blocked))
  await change(plugin,'inherit')
  assert.equal((await policy()).policies[await policySource(app.main)].approval,false)
  await click(role('security-done'))
  await run(false)
  console.log('PASS tool and plugin bans override every source and preserve independent defaults')

  await app.close()
  app=undefined
  const old=JSON.stringify({'rmt-files':{stamp:files.stamp,default:'prompt',
    tools:{[before.policyKey]:{definition:before.definition,mode:'approve'}}}})
  await writeFile(file,old)
  await start([child,parent])
  await wait(el(migration)+'?.innerText.includes("定时核对乙")')
  await reviewShot(app,'source-policy-migration')
  assert.ok(!await ui('!!'+el(migration+' input:checked')))
  assert.ok(Object.values((await policy()).policies).every(p=>p.approval))
  await click(role('policy-later'))
  assert.equal(await readFile(file,'utf8'),old)
  await run(true)
  await click(role('policy-review'))
  await click(migration+' input[value="'+await policySource(app.main)+'"]')
  await click(role('policy-migrate'))
  await wait('!'+el(migration))
  if(app.denyNextReview){
    const source=(await catalog()).policyDomains.find(d=>d.service==='macro'&&d.set==='automation')
    const review=app.reviews.findLast(r=>r.kind==='policy')
    assert.ok(review.text.includes(source.caller)&&review.text.includes(source.callerStamp))
  }
  const after=await policy()
  assert.equal(after.policies[await policySource(app.main)].policy,'approve')
  for(const key of [await policySource(app.main,'macro','interactive'),await policySource(app.main,'macro','recording')])assert.equal(after.policies[key].policy,'prompt')
  assert.ok(!after.policyScopes.includes('view'))
  assert.equal((await catalog()).policyMigration.length,0)
  parent.triggers[0].seconds=1
  await start([child,parent])
  await click(role('security'))
  await click('.security [data-macro-id="parent"] '+role('permission-trust'))
  await wait(el('.security [data-macro-id="parent"]')+'.innerText.includes("已信任")')
  await start()
  await wait('policyTrace.steps.some(({step})=>step.name==="read_file" && step.state==="success")')
  assert.ok(!await ui('policyTrace.steps.some(({step})=>step.state==="approval")'))
  assert.ok(await ui('JSON.stringify(policyTrace.steps).includes("合成样本乙")'))
  assert.ok(!await ui('!!'+el(migration)))
  console.log('PASS pending legacy rule, scheduled caller impact, delayed decision and macro-only timer after restart')
}catch(error){
  if(app)console.error(await ui('[document.querySelector(".toast")?.innerText,document.querySelector("dialog[open]")?.innerText,window.policyTrace]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
  }
}
