// Actual workspace and queue boundaries on the project's private test desktop.
// The fixture owns its data, processes and delays. No OS input or model calls.
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,root,getTargets,setValue,sleep,until} from '../helpers/windows.mjs'

const dir=await mkdtemp(path.join(os.tmpdir(),'rmt-resilience-'))
const home=path.join(dir,'profile'),dist=path.join(dir,'app'),port=9627
const executable=path.join(dist,'rmt-workbench.exe')
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const file=name=>path.join(dir,name)
const hold=name=>writeFile(file(name),'')
const release=name=>rm(file(name),{force:true})
const journal=async()=> (await readFile(file('calls'),'utf8')).trim().split('\n')
const count=async op=>(await journal()).filter(item=>item===op).length
const schema='https://agent-plugins.org/schemas/1.1.0/'
const front='rmt-macro',service='example-scheduler'
const control=role=>"document.querySelector('[data-role="+role+"]')"
const button="document.querySelector('button[data-workspace=rmt-macro]')"
let app,page
const rpc=(method,params={})=>app.main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.code,detail:e.detail})))")
async function toggle(name,enabled){
  const entry=(await rpc('tools.catalog')).plugins.find(p=>p.name===name)
  assert.ok(entry,name)
  const reply=await rpc('plugins.setEnabled',{name,stamp:entry.stamp,enabled})
  assert.equal(reply.plugins?.find(p=>p.name===name)?.enabled,enabled,JSON.stringify(reply.detail??reply.pluginWarnings))
}
async function launchApp(){
  await until('free fixture port',async()=>!(await getTargets(port)).length)
  app=await launch({home,executable,port})
  assert.ok(app.denyNextReview)
}
const setup=`
  import {appendFileSync,existsSync,writeFileSync,readFileSync} from 'node:fs'
  import {join} from 'node:path'
  import {setTimeout as delay} from 'node:timers/promises'
  const file=name=>join(${JSON.stringify(dir)},name)
  const record=value=>appendFileSync(file('calls'),value+'\\n')
  async function held(name,signal){
    writeFileSync(file(name+'-entered'),'')
    while(existsSync(file(name)))await delay(20,undefined,{signal})
  }
`
async function packageFiles(name,doc,files){
  const folder=path.join(home,'plugins',name)
  await mkdir(folder,{recursive:true})
  await writeFile(path.join(folder,'plugin.json'),JSON.stringify({$schema:schema+'plugin.schema.json',name,version:'1.0.0',...doc}))
  for(const [filename,content] of Object.entries(files))await writeFile(path.join(folder,filename),content)
  return folder
}
async function provider(name,spec,script){
  const ext={requires:{runtime:{node:'>=22'}},runtimeService:{api:1,script:'server.mjs',...spec}}
  const folder=await packageFiles(name,{extensions:{'local.rmt.workbench':ext}},
    {'server.mjs':"import {serve} from './service.mjs'\n"+setup+script})
  await copyFile(path.join(root,'sdk/service.mjs'),path.join(folder,'service.mjs'))
}
async function fixtures(){
  await mkdir(path.join(dist,'plugins'),{recursive:true})
  for(const name of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip','plugins/rmt-macro.zip'])
    await copyFile(path.join(source,name),path.join(dist,name))
  await hold('calls')
  await packageFiles('slow-list',{},{
    'mcp.json':JSON.stringify({$schema:schema+'mcp.schema.json',mcpServers:{slow:{type:'stdio',command:'node',args:['list.mjs']}}}),
    'list.mjs':setup+`
      import {createInterface} from 'node:readline'
      createInterface({input:process.stdin}).on('line',async line=>{
        const {id,method,params}=JSON.parse(line)
        if(id===undefined)return
        const result=method==='initialize'?{protocolVersion:params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:'slow',version:'1'}}:{tools:[]}
        if(method==='tools/list')await held('list')
        process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\\n')
      }).on('close',()=>process.exit())
    `
  })
  await provider('example-observer',{provides:{observer:1},background:true,contract:{requires:['observer.v1'],operations:{count:{}}}},`
    await serve('observer',1,ctx=>{
      ctx.register('count',()=>1)
      ctx.on('background',()=>record('observer'))
    })
  `)
  const manifest=JSON.parse(await readFile(path.join(root,'packs/macro/plugin.json')))
  const methods=manifest.extensions['local.rmt.workbench'].frontend.requiredOperations.macro
  const operations=Object.fromEntries(methods.map(name=>[name,{}]))
  operations.run={write:true,timeout:450}
  operations.open={timeout:30000,result:{type:'object',properties:{revision:{type:'string'}},required:['revision']}}
  operations.put={write:true,params:{type:'object',required:['revision'],properties:{revision:{type:'string'}}}}
  for(const key of ['debug','versions','pause','record'])operations[key]={optional:true}
  await provider(service,{provides:{macro:1},taskSource:'macro',background:true,
    contract:{contractId:'rmt.macro/v1',operations,requires:['macro.v1'],initializer:'ready',quiesce:true,resume:true,toolSets:{pick:'automation'}}},`
    await serve('macro',1,ctx=>{
      const triggers={errors:{},next:{},paused:false,emergency:false,pending:[],expired:[]}
      ctx.on('background',()=>record('background'))
      ctx.on('resume',()=>record('resume'))
      ctx.on('quiesce',()=>true)
      const saved=()=>existsSync(file('book'))?JSON.parse(readFileSync(file('book'),'utf8')):{
        revision:'rev',library:{version:1,items:[
          {kind:'macro',id:'demo',name:'测试',parent:null,steps:[{kind:'return',id:'value',value:1}]}
        ]}}
      ctx.register('open',async(params,{signal})=>{
        if(params?.revisionOnly){
          record('probe')
          return {revision:saved().revision}
        }
        record('open')
        await held('open',signal)
        return {referenceVersion:2,triggers,...saved()}
      })
      ctx.register('put',({operationId,revision,library,updates})=>{
        if(existsSync(file('conflict'))||saved().revision!==revision)throw ctx.failure('macroConflict','revision changed')
        const prior=saved().library
        if(!library)for(const item of updates)Object.assign(prior.items.find(x=>x.id===item.id),item)
        const next={operationId,revision:revision+'-saved',library:library??prior}
        writeFileSync(file('book'),JSON.stringify(next))
        record('macroSave')
        return {revision:next.revision}
      })
      ctx.register('writeStatus',({operationId})=>saved().operationId===operationId?
        {state:'committed',value:{revision:saved().revision}}:{state:'unknown'})
      ctx.register('permissions',()=>({rows:[],triggers}))
      ctx.register('backupDraft',({library})=>{writeFileSync(file('backup'),JSON.stringify(library));return {id:'backup'}})
      ctx.register('pauseTriggers',({paused})=>({...triggers,paused}))
      ctx.register('decide',()=>{})
      const active=new Map()
      function stop(id){
        const task=active.get(id)
        if(!task)return
        active.delete(id)
        record('stopped')
        task.finish('stopped')
        ctx.emit('done',{id,cancelled:true})
      }
      ctx.register('stop',({id})=>stop(id))
      ctx.register('stopAll',()=>{for(const id of active.keys())stop(id)})
      ctx.register('instances',()=>[])
      ctx.register('shared',()=>({version:1,variables:{}}))
      ctx.register('ready',()=>{record('ready');return {hostTriggers:true}})
      ctx.register('triggerGate',()=>({hostTriggers:true}))
      ctx.register('running',({id})=>{record('query');return active.has(id)})
      ctx.register('run',async({id,macroId})=>{
        record('run')
        const task=ctx.tasks.start({id,name:'测试',owner:macroId,stop:()=>stop(id)})
        if(existsSync(file('holdRun'))){
          active.set(id,task)
          return {}
        }
        if(existsSync(file('crash'))){
          held('crash').then(()=>process.exit(0))
          return {}
        }
        // The terminal state reaches the host, while both the original
        // receipt and the business completion event are unavailable.
        task.finish('success','ok')
        await delay(1600)
        return {}
      })
    })
  `)
}
async function activeWorkspace(name){
  // The tab is mounted before the sandbox navigates away from about:blank.
  // Capture its execution context only after the frame's activation message.
  // This does not wait for the library or conversation history to load.
  await app.main.wait(`!!document.querySelector('button[data-workspace="${name}"]') &&
    document.querySelector('iframe[data-workspace="${name}"]')?.inert===false`)
  return app.main.workspace(name)
}
async function openEditor(){
  page=await activeWorkspace(front)
  await page.wait("!!document.querySelector('[data-macro-id=demo]')")
  await page.eval("document.querySelector('[data-macro-id=demo]').click();true")
  await page.wait('!'+control('macro-run')+'.disabled')
}
async function basicEditor(){
  const status=(await rpc('services.list')).find(s=>s.name==='macro')
  assert.equal(status.registration,'verified',JSON.stringify(status))
  for(const role of ['macro-debug','macro-record','macro-versions','macro-import','macro-export-all']){
    assert.ok(await page.eval(control(role)+'.hidden'),role+' requires missing optional methods')
  }
  await hold('conflict')
  const click=role=>page.eval(control(role)+'.click();true')
  await click('macro-title')
  await setValue(page,'#action input','独立实现已保存')
  await click('macro-rename-ok')
  await page.wait(control('macro-save')+'.textContent.includes("处理冲突")')
  assert.equal(await count('macroSave'),0)
  await release('conflict')
  await click('macro-save')
  await page.wait('!!'+control('macro-retry-original'))
  await click('macro-retry-original')
  await page.wait(control('macro-save')+'.textContent.includes("已保存")')
  assert.equal(await count('probe'),1)
  assert.equal(await count('macroSave'),1)
  assert.equal(JSON.parse(await readFile(file('book'),'utf8')).library.items[0].name,'独立实现已保存')
  await hold('holdRun')
  await run()
  await page.wait('!'+control('macro-stop')+'.hidden')
  await until('accepted run',async()=>(await rpc('tasks.snapshot')).active.some(t=>t.source==='macro'))
  assert.ok(await page.eval(control('macro-run-pause')+'.hidden'))
  await click('macro-stop')
  await page.wait(control('macro-status')+'.dataset.state==="stopped"')
  assert.equal(await count('stopped'),1)
  assert.equal(await count('run'),1)
  await release('holdRun')
  console.log('PASS independent macro editor without optional methods, conflict, probe, save, run and stop')
}
async function localInspection(){
  const click=role=>page.eval(control(role)+'.click();true')
  const inspect=async()=>{
    await click('macro-assist')
    await page.wait('!!'+control('assist-mode'))
    await page.eval(`{const mode=${control('assist-mode')};mode.value='inspect';mode.dispatchEvent(new Event('change'))}true`)
  }
  const panel="document.querySelector('.mx-editor')"
  await inspect()
  await page.wait(panel+'.textContent.includes("本地引用检查仍可用")')
  assert.ok(await page.eval(control('assist-send')+'.disabled'))
  assert.ok(await page.eval(panel+'.textContent.includes("未发现命名变量")'))
  await click('assist-close')
}
const run=()=>page.eval(control('macro-run')+'.click();true')
try{
  await fixtures()
  await launchApp()
  for(const name of ['slow-list','example-observer',service])await toggle(name,true)
  await openEditor()
  await until('first startup',async()=>await count('ready')===1)
  await basicEditor()
  await localInspection()
  await app.close()
  app=page=undefined
  await hold('calls')
  for(const key of ['list','open']){
    await release(key+'-entered')
    await hold(key)
  }
  await launchApp()
  await until('delayed MCP endpoint',()=>existsSync(file('list-entered')))
  await until('unrelated service',async()=>await count('observer')===1)
  assert.equal((await rpc('tools.catalog')).toolsReady,false)
  assert.ok(await app.main.eval('!!'+button))
  assert.equal(await count('open'),0)
  assert.equal(await count('background'),0)
  assert.equal(await count('ready'),0)
  await release('list')
  await until('library cold read',()=>existsSync(file('open-entered')))
  await sleep(5400)
  assert.ok(await app.main.eval('!!'+button),'cold reads do not consume the activation deadline')
  await release('open')
  await openEditor()
  assert.ok(await page.eval(control('macro-title')+'.textContent.includes("独立实现已保存")'))
  await until('workspace initialized',async()=>await count('ready')===1)
  assert.equal(await count('open'),1)
  assert.equal(await count('background'),0)
  console.log('PASS metadata and independent background service before MCP, one startup after a 5.4 s workspace read')
  await hold('crash')
  await run()
  await until('acknowledged native task',async()=>(await rpc('tasks.snapshot')).active.some(t=>t.source==='macro'))
  await page.wait('!'+control('macro-stop')+'.hidden')
  await release('crash')
  await page.wait(control('macro-status')+'.dataset.state==="error"')
  assert.match(await page.eval(control('macro-status')+'.title'),/断开|中断/)
  assert.ok(await page.eval('!'+control('macro-run')+'.disabled'))
  await until('automatic resume',async()=>await count('resume')===1)
  assert.equal(await count('run'),1)
  assert.equal(await count('ready'),1)
  const tasks=await rpc('tasks.snapshot')
  assert.ok(!tasks.active.some(t=>t.source==='macro'))
  assert.ok(tasks.failures.some(t=>t.source==='macro'))
  console.log('PASS confirmed run interrupted by service exit settles both task center and macro editor without replay')
  await run()
  await page.wait(control('macro-status')+'.dataset.state==="success"')
  assert.equal(await count('query'),1)
  await sleep(1750)
  assert.equal(await count('run'),2)
  assert.ok(await page.eval('!'+control('macro-run')+'.disabled'))
  assert.equal(await page.eval(control('macro-status')+'.dataset.state'),'success')
  console.log('PASS fast task with lost launch receipt settles from host history, ignores late reply, runs only once')
  await toggle(front,false)
  await app.main.wait('!'+button)
  await hold('open')
  await toggle(front,true)
  await until('held second open',async()=>await count('open')===2)
  await toggle(front,false)
  await app.main.wait('!'+button)
  await release('open')
  await sleep(300)
  assert.equal(await app.main.eval('!!'+button),false)
  assert.equal(await count('ready'),1)
  await toggle(front,true)
  await openEditor()
  await until('new activation',async()=>await count('ready')===2)
  assert.equal(await count('open'),3)
  console.log('PASS disabled workspace drops delayed hydration and reactivates with a fresh read')
}catch(error){
  console.error('Fixture calls',await journal().catch(()=>[]))
  if(app)console.error(await app.main.eval("[document.querySelector('.toast')?.textContent,document.body.innerText.slice(0,130)]").catch(()=>null))
  if(page)console.error(await page.eval("document.body.innerText.slice(0,260)").catch(()=>null))
  throw error
}finally{
  for(const name of ['list','open','crash'])await release(name)
  try{await app?.close()}finally{
    assert.equal(path.dirname(dir),path.resolve(os.tmpdir()))
    assert.ok(path.basename(dir).startsWith('rmt-resilience-'))
    await rm(dir,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
