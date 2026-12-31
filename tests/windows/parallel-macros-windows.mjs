// Real WebView and worker processes. Only arithmetic and a disposable, file-gated
// MCP fixture run here. No model, simulated input or user plugins are needed.
import {macroWorkspace,enableMacroPlugin,setMacroPolicy} from '../helpers/macro-policy.mjs'
import {createMacroStore,fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {existsSync} from 'node:fs'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {setTimeout as sleep} from 'node:timers/promises'
import {getTargets,launch,reviewFixtureTools,root,trustFixtureMacro,until} from '../helpers/windows.mjs'

const port=9385
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-parallel-'))
const plugin=path.join(home,'plugins','probe')
const data=()=>fixtureData(home,'probe')
const entered=id=>path.join(data(),'entered-'+id)
const release=()=>path.join(data(),'release')
const ids=[101,202]
const marker=id=>id*100001
const calc=(id,n)=>({id,kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression:String(n)}})
const items=ids.map(id=>({
  id:String(id),kind:'macro',name:'并行计算 '+id,parent:null,steps:[
    calc('before'+id,marker(id)),
    {id:'gate'+id,kind:'tool',plugin:'probe',server:'probe/worker',rawName:'first',args:{hold:id}},
    calc('after'+id,marker(id)+1)
  ]
}))
let app,page
const role=name=>'[data-role="'+name+'"]'
const row=id=>'[data-macro-id="'+id+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function click(name,selector=role(name)){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function prepare(){
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(plugin,{recursive:true})
  await mkdir(createMacroStore(home))
  await copyFile(path.join(root,'tests','fixtures','instances.mjs'),path.join(plugin,'instances.mjs'))
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{
      services:{worker:{instance:'isolated'}},
      requires:{capabilities:['mcp.metadata.v1']},
      toolMetadata:{'local.rmt.actions.v1':{'worker/first':{macro:true}}},
      toolAudiences:{'worker/first':['automation']}
    }}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',
    mcpServers:{worker:{type:'stdio',command:'node',args:['instances.mjs']}}
  }))
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items}))
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await enableMacroPlugin(app,'probe','first')
  page=await macroWorkspace(app)
  await setMacroPolicy(app,page,'probe','first','prompt')
  for(const item of items){
    await select(item.id)
    await reviewFixtureTools(page,item.steps.filter(step=>step.plugin==='probe'))
    await trustFixtureMacro(ui,item.id)
  }
}

// Recheck ownership, executable and command line immediately before simulating
// failure. Keep a handle open across the check so the PID cannot be reused.
function workers(crash){
  assert.equal(app.child.exitCode,null)
  const script=String.raw`
    $ErrorActionPreference='Stop'
    $owner=Get-Process -Id $env:RMT_TEST_PID
    if ($env:RMT_TEST_CRASH) {
      $victim=Get-Process -Id $env:RMT_TEST_CRASH
      [void]$victim.Handle
    }
    $expected=Join-Path (Split-Path -Parent $owner.Path) 'plugins\rmt-macro-service\bin\rmt-macro-service.exe'
    $service=@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$env:RMT_TEST_PID AND Name='rmt-macro-service.exe'")
    if ($service.Count -ne 1 -or $service[0].ExecutablePath -ne $expected -or
        $service[0].CommandLine -notmatch '(?:^|\s)--serve(?:\s|$)') {throw '未确认测试宏服务归属'}
    $children=@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($service[0].ProcessId) AND Name='rmt-macro-service.exe'")
    foreach ($child in $children) {
      if ($child.ExecutablePath -ne $expected -or
          $child.CommandLine -notmatch '(?:^|\s)--macro-worker(?:\s|$)') {throw '未确认宏工作进程归属'}
    }
    $ids=@($children | ForEach-Object { $_.ProcessId })
    if ($env:RMT_TEST_CRASH) {
      if ($ids.Count -ne 2 -or $victim.Id -notin $ids) {throw 'Expected two test workers'}
      $victim.Kill()
    }
    ConvertTo-Json -Compress -InputObject $ids
  `
  return JSON.parse(execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',script],{
    windowsHide:true,encoding:'utf8',timeout:10000,
    env:{...process.env,RMT_TEST_PID:String(app.child.pid),RMT_TEST_CRASH:String(crash??'')}
  }))
}
async function select(id){
  await click(String(id),row(id))
  await wait(el(row(id))+'.ariaCurrent==="true"')
}
async function prompt(id){
  await wait(el(row(id))+'.dataset.runState==="approval"')
  await wait(el('.mc-prompt pre')+'?.textContent.includes("'+id+'")')
}
async function check(id,state){
  await select(id)
  await wait(el(role('macro-status'))+'.dataset.state==="'+state+'"')
  const values=await ui(`[...document.querySelectorAll('.mc-log [data-state=success] [data-role=macro-result]')]
    .map(e=>JSON.parse(e.textContent).value).filter(v=>typeof v==='number')`)
  const expected=[marker(id)]
  if(state==='success')expected.push(marker(id)+1)
  assert.deepEqual(values,expected,'calculation log for '+id+' in '+state)
}

async function pair(mode){
  const [a,b]=ids
  for(const file of [release(),entered(a),entered(b)])await rm(file,{force:true})
  await select(a)
  await click('macro-run')
  await prompt(a)
  const first=workers()
  assert.equal(first.length,1)
  await select(b)
  await click('macro-run')
  await prompt(b)
  const both=workers()
  assert.equal(both.length,2)
  assert.ok(both.includes(first[0]))
  const other=both.find(pid=>pid!==first[0])
  assert.ok(other)
  if(mode==='before-approval'){
    await click('macro-live')
    await wait(el(row(a))+'.ariaCurrent==="true"')
    workers(first[0])
    await check(a,'error')
    await select(b)
    await prompt(b)
    assert.deepEqual(workers(),[other])
    await click('macro-stop')
    await check(b,'stopped')
    await until('工作进程均已退出',()=>workers().length===0)
    assert.ok(ids.every(id=>!existsSync(entered(id))))
    console.log('通过：切换待批实例，批准前一个工作进程异常退出，另一个仍可独立停止')
    return
  }

  await click('macro-once')
  await until('second call entered',()=>existsSync(entered(b)))
  await select(a)
  await prompt(a)
  assert.ok(!existsSync(entered(a)),'approval leaked to another run')
  await click('macro-once')
  await until('first call entered',()=>existsSync(entered(a)))
  await check(b,'running')
  await check(a,'running')
  if(mode==='all'){
    await click('macro-stop-all')
    await check(a,'stopped')
    await check(b,'stopped')
  }else{
    if(mode==='crash')workers(first[0])
    else await click('macro-stop')
    await check(a,mode==='crash'?'error':'stopped')
    await check(b,'running')
    await until('only the original second worker remains',()=>{
      const remaining=workers()
      return remaining.length===1 && remaining[0]===other
    })
    await writeFile(release(),'')
    await check(b,'success')
    await check(a,mode==='crash'?'error':'stopped')
  }
  await until('all workers exited',()=>workers().length===0)
  assert.equal(await ui('document.querySelectorAll("[data-macro-id][data-run-state]").length'),0)
  console.log('PASS parallel approvals, independent workers and logs, '+mode)
}

async function timers(){
  // 定时运行不允许逐次询问。恢复当前测试工具的默认策略，用原有文件门控保持两个任务运行。
  await setMacroPolicy(app,page,'probe','first','inherit')
  for(const file of [release(),...ids.map(entered)])await rm(file,{force:true})
  await app.close()
  app=undefined
  const library=macroFile(home,'library.json')
  const reviewed=JSON.parse(await readFile(library,'utf8'))
  const scheduled=reviewed.items.map(item=>({...item,triggers:[
    {kind:'interval',id:'timer'+item.id,seconds:1,enabled:true}
  ]}))
  await writeFile(library,JSON.stringify({...reviewed,items:scheduled}))
  app=await launch({home,port})
  page=await macroWorkspace(app)
  for(const id of ids)await trustFixtureMacro(ui,String(id))
  const running='document.querySelectorAll("[data-macro-id][data-run-state=running]").length'
  await wait(running+'===2')
  await until('两个定时器分别进入测试工具',()=>ids.every(id=>existsSync(entered(id))))
  const initial=workers().sort()
  assert.equal(initial.length,2)
  await sleep(1200)
  assert.deepEqual(workers().sort(),initial,'busy timers must not replace either worker')
  await click('macro-pause')
  await click('macro-live')
  const first=await ui('document.querySelector("[data-macro-id][aria-current=true]").dataset.macroId')
  await click('macro-live')
  await wait(el(row(first))+'.ariaCurrent!=="true"')
  workers(initial[0])
  await wait(running+'===1')
  const remaining=await ui('document.querySelector("[data-macro-id][data-run-state=running]").dataset.macroId')
  const other=ids.find(id=>String(id)!==remaining)
  await check(other,'error')
  await select(remaining)
  await check(Number(remaining),'running')
  await click('macro-stop')
  await check(Number(remaining),'stopped')
  await until('定时工作进程均已退出',()=>workers().length===0)
  console.log('通过：两个定时宏并发且不重复启动，切换、进程异常与单独停止互不干扰')
}

try{
  await prepare()
  for(const mode of ['stop','crash','all','before-approval'])await pair(mode)
  await timers()
}catch(error){
  if(app&&page)console.error('Macro status:',await ui(el(role('macro-status'))+'?.textContent').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-parallel-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
