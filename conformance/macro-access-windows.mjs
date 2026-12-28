// Disposable WebView, real native workers and MCP. No system input, model or network tools.
import assert from 'node:assert/strict'
import {mkdtemp,writeFile,readFile,rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import path from 'node:path'
import os from 'node:os'
import {launch,setValue,sleep} from './windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-macro-access-'))
const sample=path.join(home,'fixture.txt'),library=path.join(home,'macros','library.json')
let app
const ui=s=>app.main.eval(s),wait=s=>app.main.wait(s)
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
  await wait('!'+el(role('home-macro-new'))+'.disabled')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    window.trace={reviews:0,steps:[],done:[],started:[]}
    for(const key of ['step','done','started'])runtimeEvents.addEventListener('macro.'+key,({detail})=>trace[key==='step'?'steps':key].push(detail))
    new MutationObserver(records=>{for(const r of records)for(const el of r.addedNodes)
      if(el.querySelector?.('[data-role="trust-scope"]'))trace.reviews++
    }).observe(document.body,{childList:true})
  })`)
}
async function run(review=false,expected=2){
  const before=await ui('trace.reviews')
  await ui('trace.steps=[];trace.done=[];true')
  await click('macro-run')
  if(review)await click('trust-scope')
  await wait('trace.done.length>0')
  const t=await ui('trace')
  assert.equal(t.reviews-before,Number(review))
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
    await setValue(app.main,'[data-test-path="'+i+'"]',sample)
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
  const id=JSON.parse(await readFile(library,'utf8')).items[0].id
  await boot()
  await select(id)
  await run()
  console.log('PASS self-authored file reads, 2 steps × 3 runs including restart, 0 prompts')
  const {revision}=await call('macro.open')
  const items=[{kind:'macro',name:'导入子宏',id:'child',trusted:true,source:'自建',steps:[read('a'),read('b')]},
    {kind:'macro',name:'父宏',id:'parent',steps:[{kind:'call',id:'sync',macroId:'child',args:{}},
      {kind:'call',id:'async',macroId:'child',mode:'async',args:{},saveAs:'task'}]}]
  await call('macro.importPackage',{referenceVersion:2,revision,items,sharedNames:[],sharedReuse:[]})
  await boot()
  await select('child')
  await run(true)
  await run()
  await boot()
  await select('child')
  await run()
  assert.equal((await call('tools.catalog')).tools.find(t=>t.name==='read_file').policies.chat.approval,true)
  await click('settings')
  await click('security')
  await click('.security [data-macro-id="child"] '+role('permission-inspect'))
  await wait('!!document.querySelector(".ai-review[open] pre")')
  assert.equal(await ui('!!document.querySelector(".ai-review [data-role=trust-scope]")'),false)
  await click('.ai-review footer button:first-child')
  await click('.security [data-macro-id="child"] '+role('permission-revoke'))
  await wait(el('.security [data-macro-id="child"]')+'.innerText.includes("运行前核对")')
  await click('security-done')
  await ui('document.querySelector("#settings").close();true')
  await run(true)
  console.log('PASS import first trust, repeat, restart, chat isolation, revocation and renewed trust')
  await ui('trace.steps=[];trace.done=[];true')
  const live=await call('macro.open')
  await Promise.all(['child',id].map((macroId,i)=>call('macro.run',{macroId,id:'parallel'+i,revision:live.revision})))
  await wait('trace.done.length===2')
  assert.equal(await ui('trace.steps.some(e=>e.ticket)||trace.done.some(e=>e.error||e.cancelled)'),false)
  assert.equal(await ui('trace.steps.filter(e=>e.step.name==="read_file"&&e.step.state==="success").length'),4)
  console.log('PASS two parallel macros complete four reads without approval')
  await select('parent')
  await click('macro-triggers')
  await click('trigger-add-interval')
  await setValue(app.main,role('trigger-seconds'),'2')
  await click('trigger-save')
  await click('.ai-review footer button:first-child')
  await click('trigger-cancel')
  assert.equal(JSON.parse(await readFile(library,'utf8')).items.find(m=>m.id==='parent').triggers,undefined)
  await click('macro-triggers')
  await click('trigger-add-interval')
  await setValue(app.main,role('trigger-seconds'),'2')
  await click('trigger-save')
  await ui('trace.steps=[];trace.done=[];true')
  await click('trust-scope')
  await wait('!document.querySelector("#macro-triggers[open]")')
  await wait('trace.done.length>=4')
  const t=await ui('trace')
  assert.ok(t.started.length>=2)
  assert.equal(t.steps.filter(e=>e.ticket).length,0)
  assert.ok(t.done.every(e=>!e.error&&!e.cancelled))
  assert.ok(t.steps.filter(e=>e.step.state==='success'&&e.step.name==='read_file').length>=8)
  console.log('PASS cancelled draft, timer twice with synchronous and asynchronous children, 8 reads, 0 step prompts')
  await boot()
  await wait('trace.done.length>=2')
  assert.equal(await ui('trace.steps.some(s=>s.ticket)||trace.done.some(d=>d.error||d.cancelled)'),false)
  await click('settings')
  await click('security')
  const parent='.security [data-macro-id="parent"] '
  await click(parent+role('permission-stopAuto'))
  await wait(el(parent)+'.innerText.includes("已暂停")')
  const stopped=await ui('trace.started.length')
  await sleep(2400)
  assert.equal(await ui('trace.started.length'),stopped)
  assert.match(await ui(el(parent)+'.innerText'),/允许执行/)
  await click(parent+role('permission-automatic'))
  await click('trust-scope')
  await wait('trace.started.length>'+stopped)
  console.log('PASS read-only scope inspection, stop only automatic execution, renew and resume')
  await click('.security [data-macro-id="child"] '+role('permission-deny'))
  await wait(el('.security [data-macro-id="parent"]')+'.innerText.includes("已暂停")')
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
