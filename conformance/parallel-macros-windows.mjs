// Real WebView and worker processes. Only arithmetic and a disposable, file-gated
// MCP fixture run here. No model, simulated input or user plugins are needed.
import {fixtureData,macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {existsSync} from 'node:fs'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {setTimeout as sleep} from 'node:timers/promises'
import {getTargets,launch,reviewFixtureTools,root,until} from './windows.mjs'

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
let app
const role=name=>'[data-role="'+name+'"]'
const row=id=>'[data-macro-id="'+id+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(name,selector=role(name)){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function prepare(){
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await mkdir(plugin,{recursive:true})
  await mkdir(path.join(home,'macros'))
  await copyFile(path.join(root,'conformance','fixtures','instances.mjs'),path.join(plugin,'instances.mjs'))
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{
      services:{worker:{instance:'isolated'}},tools:{'worker/first':{macro:true}}
    }}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',
    mcpServers:{worker:{type:'stdio',command:'node',args:['instances.mjs']}}
  }))
  await writeFile(path.join(home,'macros','library.json'),JSON.stringify({version:1,items}))
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await click('tool-manage')
  await ui(el('details'+role('plugins'))+'.open=true')
  await click('enable fixture','button[data-plugin="probe"]'+role('plugin-enable'))
  await wait('!!'+el('input[data-tool$="__first"]'))
  await ui('document.querySelector("#tool-menu").hidePopover();true')
  for(const item of items){
    await select(item.id)
    await reviewFixtureTools(app.main,item.steps.filter(step=>step.plugin==='probe'))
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
    $children=@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$env:RMT_TEST_PID AND Name='rmt-workbench.exe'")
    foreach ($child in $children) {
      if (!$owner.Path -or $child.ExecutablePath -ne $owner.Path -or
          $child.CommandLine -notmatch '(?:^|\s)--macro-worker(?:\s|$)') {throw 'Unexpected workbench child'}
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
  await app.close()
  app=undefined
  const library=macroFile(home,'library.json')
  const reviewed=JSON.parse(await readFile(library,'utf8'))
  const scheduled=reviewed.items.map(item=>({...item,triggers:[
    {kind:'interval',id:'timer'+item.id,seconds:1,enabled:true}
  ]}))
  await writeFile(library,JSON.stringify({...reviewed,items:scheduled}))
  app=await launch({home,port})
  const pending='document.querySelectorAll("[data-macro-id][data-run-state=approval]").length'
  await wait(pending+'===2')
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
  await wait(pending+'===1')
  const remaining=await ui('document.querySelector("[data-macro-id][data-run-state=approval]").dataset.macroId')
  const other=ids.find(id=>String(id)!==remaining)
  await check(other,'error')
  await select(remaining)
  await prompt(remaining)
  await click('macro-stop')
  await check(Number(remaining),'stopped')
  assert.deepEqual(workers(),[])
  console.log('PASS simultaneous timers, duplicate suppression, switching approvals and crash before approval')
}

try{
  await prepare()
  for(const mode of ['stop','crash','all'])await pair(mode)
  await timers()
}catch(error){
  if(app)console.error('Macro status:',await ui(el(role('macro-status'))+'?.textContent').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-parallel-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
