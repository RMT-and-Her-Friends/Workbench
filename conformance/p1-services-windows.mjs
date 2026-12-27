// Run through the WebView and normal macro approval path. No external
// destinations, foreground selection, keystrokes or user process targets.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdtemp,rm} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue,until} from './windows.mjs'

const port=9444
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-services-'))
const role=name=>'[data-role="'+name+'"]'
const param=name=>'[data-param="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
let app,fixture
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
}
async function add(tool){
  await click(role('macro-add'))
  await click('[data-macro-tool="'+tool+'"]')
}
async function create(tool,fields){
  await click(role('macro-new'))
  await add(tool)
  for(const [key,value] of Object.entries(fields))await fill(param(key),String(value))
  await fill(role('macro-variable'),'服务结果')
  await add('return')
  await click(role('return-bind'))
  await fill(role('return-value'),'服务结果')
}
async function run(...expected){
  await ui('window.completed=null;true')
  await click(role('macro-run'))
  const prompt=await wait(el('.mc-prompt pre')+'?.textContent || (window.completed && "missing prompt")')
  assert.notEqual(prompt,'missing prompt',await ui(status+'.textContent'))
  for(const text of expected)assert.ok(prompt.includes(text),'missing confirmation detail: '+text)
}
async function finish(state){
  const result=await wait('window.completed')
  assert.equal(await ui(status+'.dataset.state'),state,await ui(status+'.textContent'))
  if(state==='success')return JSON.parse(result.returnValue)
}
async function approve(){
  await click(role('macro-once'))
  return finish('success')
}

const requests=[]
let hold=false,disconnected=false
const reply='本机响应 🐰'
const server=createServer((req,res)=>{
  const chunks=[]
  req.on('data',chunk=>chunks.push(chunk))
  req.on('end',()=>{
    requests.push({method:req.method,path:req.url,token:req.headers['x-test'],body:Buffer.concat(chunks).toString('utf8')})
    if(hold){
      res.on('close',()=>{disconnected=!res.writableEnded})
      res.writeHead(200,{'Content-Type':'text/plain; charset=utf-8'})
      res.write('partial')
    }else{
      res.writeHead(201,{'Content-Type':'text/plain; charset=utf-8'})
      res.end(reply)
    }
  })
})
async function verifyInteraction(){
  await create('request_input',{mode:'确认',prompt:'交互超时测试',timeout_ms:1000})
  await run('交互超时测试')
  assert.deepEqual(await approve(),{accepted:false,value:null,reason:'timeout'})
  await create('show_notification',{text:'若梦兔通知测试',wait:true,countdown:true,duration_ms:750})
  await run('若梦兔通知测试')
  assert.deepEqual(await approve(),{shown:true})
  await create('key_state',{key:'F24'})
  await run('F24')
  assert.equal(typeof (await approve()).pressed,'boolean')
  console.log('PASS macro-only interaction, timeout, notification and read-only key state')
}

async function verifyHttp(){
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const route='/submit?test='+randomUUID()
  const url='http://127.0.0.1:'+server.address().port+route
  const token=randomUUID(),body='只发至测试服务 🐰'
  const expected={method:'POST',path:route,token,body}
  await create('http_request',{method:'POST',url,headers:JSON.stringify({'X-Test':token}),body,timeout_ms:15000})
  const prompt=()=>run('POST',url,'X-Test',token,body)
  await prompt()
  await click(role('macro-deny'))
  await finish('error')
  await prompt()
  await click(role('macro-stop'))
  await finish('stopped')
  await prompt()
  assert.deepEqual(requests,[],'nothing may leave the app before approval')
  assert.deepEqual(await approve(),{ok:true,status:201,body:reply,bytes:Buffer.byteLength(reply)})
  assert.deepEqual(requests,[expected])
  console.log('PASS HTTP approval, denial, pending stop, request content and typed response')

  hold=true
  await prompt()
  await click(role('macro-once'))
  await until('HTTP body in flight',()=>requests.length===2)
  await click(role('macro-stop'))
  await finish('stopped')
  await until('cancelled HTTP connection closed',()=>disconnected,3000)
  assert.deepEqual(requests,[expected,expected])
  console.log('PASS Stop disconnects a pending response without resending')
}

function openFixture(){
  const script=`
    $ErrorActionPreference='Stop'
    $ProgressPreference='SilentlyContinue'
    Add-Type -AssemblyName System.Windows.Forms
    $form=New-Object Windows.Forms.Form
    $form.Text='RMT disposable process '+$PID
    $form.WindowState='Minimized'
    $form.Add_Shown({
      $started=[Diagnostics.Process]::GetCurrentProcess().StartTime.ToFileTimeUtc()
      [Console]::WriteLine(('READY {0}:{1}' -f $PID,$started))
    })
    $timer=New-Object Windows.Forms.Timer
    $timer.Interval=45000
    $timer.Add_Tick({ [Environment]::Exit(2) })
    $timer.Start()
    [Windows.Forms.Application]::Run($form)
    [Console]::WriteLine('CLOSED')
  `
  const exe=path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe')
  return spawn(exe,['-NoProfile','-NonInteractive','-STA','-EncodedCommand',Buffer.from(script,'utf16le').toString('base64')],
    {windowsHide:true,cwd:home,stdio:['ignore','pipe','inherit'],timeout:50000})
}
async function verifyProcess(){
  fixture=openFixture()
  let output=''
  fixture.stdout.setEncoding('utf8').on('data',s=>{output+=s})
  await once(fixture,'spawn')
  const exited=once(fixture,'close')
  const pid=fixture.pid
  const ready=await until('disposable window ready',()=>output.match(/^READY (\d+):(\d+)\r?$/m))
  assert.equal(ready[1],String(pid))
  await create('process_exists',{pid,name:'powershell.exe'})
  await run(String(pid))
  assert.deepEqual(await approve(),{exists:true})
  await create('list_processes',{pid})
  await run(String(pid))
  const {count,processes,truncated}=await approve()
  assert.equal(count,1)
  assert.equal(truncated,false)
  assert.equal(processes.length,1)
  const target=processes[0]
  assert.equal(target.pid,pid)
  assert.equal(target.name.toLowerCase(),'powershell.exe')
  // Match the child-reported creation time too. Never close by PID or name alone.
  assert.equal(target.process_id,pid+':'+ready[2]+':'+target.name)
  await create('close_process',{process_id:target.process_id})
  await run(target.process_id)
  assert.equal(fixture.exitCode,null)
  assert.equal(fixture.signalCode,null)
  assert.deepEqual(await approve(),{pid,requested:true})
  await until('disposable window closed',()=>output.includes('CLOSED'),4000)
  assert.deepEqual(await exited,[0,null])
  console.log('PASS process query, confirmed identity and cooperative window close')
}

try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>{window.completed=detail}))")
  await verifyHttp()
  await verifyProcess()
  await verifyInteraction()
  assert.ok(await app.close(),'expected a graceful exit')
  app=undefined
}catch(error){
  if(app)console.error(await ui(status+'?.textContent').catch(()=>null))
  throw error
}finally{
  if(fixture&&fixture.exitCode===null&&fixture.signalCode===null)fixture.kill()
  server.close()
  server.closeAllConnections()
  await app?.close()
  await rm(home,{recursive:true,force:true,maxRetries:12,retryDelay:100})
}
