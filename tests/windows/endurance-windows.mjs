// No simulated input. Run inside the dedicated Windows Sandbox, never on a user profile.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdir,mkdtemp,readFile,writeFile,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,nativeWindow,sleep,startProcess,until} from '../helpers/windows.mjs'

assert.equal(os.userInfo().username.toLowerCase(),'wdagutilityaccount')
const seconds=process.argv.includes('--crash-only')?0:Number(process.env.RMT_SOAK_SECONDS||3600)
assert.ok(Number.isInteger(seconds)&&(seconds>=60||seconds===0&&process.argv.includes('--crash-only')))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-soak-'))
const file=path.join(createMacroStore(home),'library.json')
const items=['a','b'].map((id,i)=>({id,name:'后台 '+id,kind:'macro',parent:null,
  triggers:[{kind:'interval',id:'tick-'+id,enabled:true,seconds:i+1}],
  steps:[{kind:'return',id:'result-'+id,value:i+1}]}))
items.push({id:'waiter',name:'退出时运行',kind:'macro',steps:[
  {id:'sleep',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:9000}}]})
let app
const ui=expr=>app.main.eval(expr)
async function start(){
  app=await launch({home,port:9464})
  await ui(`import('./protocol.js').then(({runtimeEvents:events})=>{
    const jobs=new Map()
    window.probe={a:0,b:0,failed:0}
    events.addEventListener('macro.started',({detail:d})=>jobs.set(d.id,d.macroId))
    events.addEventListener('macro.triggerError',()=>probe.failed++)
    events.addEventListener('macro.done',({detail:d})=>{
      const id=jobs.get(d.id)
      jobs.delete(d.id)
      if(!['a','b'].includes(id))return
      if(!d.returned||d.returnValue!==(id==='a'?'1':'2'))probe.failed++
      else probe[id]++
    })
  })`)
  await app.main.wait('probe.a && probe.b')
}
try {
  await mkdir(path.dirname(file))
  const original=JSON.stringify({version:1,items})
  await writeFile(file,original)
  await start()
  await ui('document.querySelector(".window-close").click()')
  await until('tray',()=>nativeWindow(app)==='hidden')
  const began=Date.now()
  let last=await ui('probe')
  while(Date.now()-began<seconds*1000){
    await sleep(Math.min(60000,Math.max(1000,seconds*1000-(Date.now()-began))))
    const sample=await ui('probe')
    console.log('tray',Math.round((Date.now()-began)/1000),sample)
    assert.equal(sample.failed,0)
    assert.ok(sample.a>last.a && sample.b>last.b)
    last=sample
    if(seconds*1000-(Date.now()-began)<3000)break
  }
  assert.ok(last.a>=seconds*.9 && last.b>=seconds*.45)
  assert.equal(nativeWindow(app),'hidden')
  if(seconds)console.log('PASS continuous hidden timers',last)
  const wake=startProcess({home,port:9466})
  assert.equal((await wake.exit).code,0)
  await until('restored',()=>nativeWindow(app)==='visible')
  // Crash only the disposable process, without asking it to flush.
  await ui('document.querySelector("[data-macro-id=waiter]").click()')
  await ui('document.querySelector("[data-role=macro-run]").click()')
  await app.main.wait('document.querySelector("[data-role=macro-status]").dataset.state==="running"')
  await sleep(450)
  assert.equal(await ui('document.querySelector("[data-role=macro-status]").dataset.state'),'running')
  const pid=app.child.pid
  assert.ok(app.child.kill())
  await app.exit
  app.main.close()
  app=null
  await sleep(2200)
  const names=execFileSync('powershell.exe',['-NoProfile','-Command',
    'Get-CimInstance Win32_Process -Filter "ParentProcessId='+pid+'" | Where-Object Name -like "rmt-*" | ForEach-Object Name'],
    {encoding:'utf8',windowsHide:true}).trim()
  console.log('residual direct children',names||'none')
  assert.equal(await readFile(macroFile(home,'library.json'),'utf8'),original)
  await start()
  assert.equal(await readFile(macroFile(home,'library.json'),'utf8'),original)
  assert.equal(await ui('document.querySelectorAll("[data-macro-id=waiter][data-run-state]").length'),0)
  assert.equal(names,'')
  console.log('PASS host killed during wait, no remaining direct RMT children, library intact and timers restarted')
} finally {
  await app?.close()
  if(path.dirname(home)===path.resolve(os.tmpdir()))await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
