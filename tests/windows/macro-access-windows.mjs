// Disposable WebView, real native workers and MCP. No system input, model or network tools.
import {macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdtemp,writeFile,readFile,rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import path from 'node:path'
import os from 'node:os'
import {policySource,launch,setValue,sleep} from '../helpers/windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-macro-access-'))
const sample=path.join(home,'fixture.txt')
let app,page
const ui=s=>page.eval(s),wait=s=>page.wait(s)
const role=r=>'[data-role="'+r+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const call=(method,params)=>ui("import('./protocol.js').then(({request})=>request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
async function click(s){
  if(!s.startsWith('[')&&!s.startsWith('.'))s=role(s)
  const node=el(s)
  await wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await ui(node+'.click();true')
}
async function boot(){
  if(app){await app.close();app=null}
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  app=await launch({home,port})
  page=await app.main.workspace("rmt-macro")
  await wait('!'+el(role('home-macro-new'))+'.disabled')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.trace={reviews:0,steps:[],done:[],started:[]}
    for(const key of ['step','done','started'])runtimeEvents.addEventListener('macro.'+key,({detail})=>trace[key==='step'?'steps':key].push(detail))
  })`)
}
async function run(expected=2){
  const before=app.reviews.length
  await ui('trace.steps=[];trace.done=[];true')
  await click('macro-run')
  await wait('trace.done.length>0')
  const t=await ui('trace')
  assert.equal(app.reviews.length,before)
  assert.ok(t.done.every(e=>!e.cancelled&&!e.error),JSON.stringify(t.done))
  assert.equal(t.steps.filter(e=>e.ticket).length,0)
  assert.equal(t.steps.filter(e=>e.step.name==='read_file'&&e.step.state==='success').length,expected)
  assert.ok(JSON.stringify(t.steps).includes('sample-742'))
}
const read=id=>({id,kind:'tool',plugin:'rmt-files',server:'files',rawName:'read_file',args:{path:sample}})
const select=id=>click('[data-macro-id="'+id+'"]')
const saved=()=>wait(el(role('macro-save'))+'.textContent.includes("已保存")')
try{
  await writeFile(sample,'sample-742')
  await boot()
  await click('home-macro-new')
  for(let i=0;i<2;i++){
    await click('macro-add')
    await click('[data-macro-tool="read_file"]')
    const field='input[data-param="path"]'
    await wait('document.querySelectorAll('+JSON.stringify(field)+').length>0')
    await ui(`document.querySelectorAll('${field}')[document.querySelectorAll('${field}').length-1].dataset.testPath='${i}';true`)
    await setValue(page,'[data-test-path="'+i+'"]',sample)
  }
  await saved()
  await run()
  await run()
  await ui('trace.steps=[];trace.done=[];true')
  await click('macro-debug')
  await click('macro-debug-continue')
  await wait('trace.done.length===1')
  assert.equal(await ui('trace.reviews||trace.steps.some(e=>e.ticket)||!!trace.done[0].error'),false)
  assert.equal(await ui('trace.steps.filter(e=>e.step.name==="read_file"&&e.step.state==="success").length'),2)
  console.log('PASS debugger executes same file reads without approval')
  const id=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].id
  await boot()
  await select(id)
  await run()
  console.log('PASS self-authored file reads, 2 steps × 3 runs including restart, 0 prompts')
  const {revision}=await call('macro.open')
  const items=[{kind:'macro',name:'导入子宏',id:'child',trusted:true,source:'自建',steps:[read('a'),read('b')]},
    {kind:'macro',name:'父宏',id:'parent',steps:[{kind:'call',id:'sync',macroId:'child',args:{}},
      {kind:'call',id:'async',macroId:'child',mode:'async',args:{},saveAs:'task'}]}]
  const batch={referenceVersion:2,revision,items,sharedNames:[],sharedReuse:[]}
  if(app.denyNextReview){
    app.denyNextReview('import')
    await assert.rejects(call('macro.importPackage',batch))
    assert.equal((await call('macro.open')).revision,revision)
    assert.equal(app.reviews.at(-1).kind,'import')
    assert.ok(app.reviews.at(-1).text.includes('导入子宏'))
  }
  const beforeImport=app.reviews.length
  await call('macro.importPackage',batch)
  if(app.denyNextReview)assert.deepEqual(app.reviews.slice(beforeImport).map(r=>r.kind),['import'])
  assert.equal((await call('macro.permissions',{revision:(await call('macro.open')).revision})).rows.find(m=>m.id==='child').source,'导入')
  await boot()
  await select('child')
  await run()
  await run()
  await boot()
  await select('child')
  await run()
  assert.equal((await call('tools.catalog')).tools.find(t=>t.name==='read_file').policies[await policySource(app.main,'macro','interactive')].approval,true)
  await click('security')
  const child='.security [data-macro-id="child"] '
  await click(child+role('permission-revoke'))
  await wait(el(child)+'.innerText.includes("未信任")')
  const blocked=app.reviews.length
  const rev=(await call('macro.open')).revision
  for(const macroId of ['child','parent']){
    await assert.rejects(call('macro.run',{macroId,id:'blocked-'+macroId,revision:rev}))
  }
  assert.equal(app.reviews.length,blocked)
  await click('security-done')
  await select('parent')
  const check='[open] [data-role="run-dependencies"]'
  await click('macro-run')
  await wait(el(check)+'?.innerText.includes("子宏待信任")')
  const issues=await ui(el(check)+'.innerText')
  for(const text of ['导入子宏','第 1 步','第 2 步'])assert.ok(issues.includes(text),issues)
  assert.equal(app.reviews.length,blocked)
  await click(check+' '+role('dependency-manage'))
  await click(child+role('permission-trust'))
  await wait(el(child)+'.innerText.includes("已信任")')
  await click('security-done')
  await click('dependency-recheck')
  await wait(el(check)+'?.innerText.includes("已通过")')
  await click('dependency-locate')
  await select('child')
  await run()
  console.log('PASS import-only trust, repeat, restart, interactive tool isolation, revocation and renewed trust')
  await ui('trace.steps=[];trace.done=[];true')
  const live=await call('macro.open')
  await Promise.all(['child',id].map((macroId,i)=>call('macro.run',{macroId,id:'parallel'+i,revision:live.revision})))
  await wait('trace.done.length===2')
  assert.equal(await ui('trace.steps.some(e=>e.ticket)||trace.done.some(e=>e.error||e.cancelled)'),false)
  assert.equal(await ui('trace.steps.filter(e=>e.step.name==="read_file"&&e.step.state==="success").length'),4)
  console.log('PASS two parallel macros complete four reads without approval')
  await select('parent')
  const beforeTimer=app.reviews.length
  await click('macro-triggers')
  await click('trigger-add-interval')
  await setValue(page,role('trigger-seconds'),'2')
  await click('trigger-cancel')
  assert.equal(JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items.find(m=>m.id==='parent').triggers,undefined)
  await click('macro-triggers')
  await click('trigger-add-interval')
  await setValue(page,role('trigger-seconds'),'2')
  await click('trigger-save')
  await ui('trace.steps=[];trace.done=[];true')
  await wait('!document.querySelector("#macro-triggers[open]")')
  await wait('trace.done.length>=4')
  const t=await ui('trace')
  assert.ok(t.started.length>=2)
  assert.equal(app.reviews.length,beforeTimer)
  assert.equal(t.steps.filter(e=>e.ticket).length,0)
  assert.ok(t.done.every(e=>!e.error&&!e.cancelled))
  assert.ok(t.steps.filter(e=>e.step.state==='success'&&e.step.name==='read_file').length>=8)
  console.log('PASS cancelled draft, timer twice with synchronous and asynchronous children, 8 reads, 0 step prompts')
  await boot()
  await wait('trace.done.length>=2')
  assert.equal(await ui('trace.steps.some(s=>s.ticket)||trace.done.some(d=>d.error||d.cancelled)'),false)
  await click('security')
  const parent='.security [data-macro-id="parent"] '
  await click(parent+role('permission-revoke'))
  await wait(el(parent)+'.innerText.includes("未信任")')
  const stopped=await ui('trace.started.length')
  await sleep(2400)
  assert.equal(await ui('trace.started.length'),stopped)
  assert.match(await ui(el(parent)+'.innerText'),/未信任/)
  await click(parent+role('permission-trust'))
  await wait('trace.started.length>'+stopped)
  console.log('PASS revocation stops automatic execution, explicit trust restores it')
  await click('.security [data-macro-id="child"] '+role('permission-deny'))
  await wait(el('.security [data-macro-id="parent"]')+'.innerText.includes("已禁止")')
  const count=await ui('trace.started.length')
  await sleep(2500)
  assert.equal(await ui('trace.started.length'),count)
  console.log('PASS timer restart and explicit child prohibition stops parent')
} catch(e){
  if(app)console.error(await ui('[document.querySelector(".toast")?.innerText,document.querySelector("dialog[open]")?.innerText,document.querySelector("[data-role=macro-status]")?.innerText,JSON.stringify(window.trace)?.slice(-1500)]').catch(()=>null))
  throw e
} finally {
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
