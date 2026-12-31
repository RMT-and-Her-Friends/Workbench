// Only the private fixture touches the filesystem. Reject clipboard access
// before the desktop service is called. All child processes self-terminate.
import assert from 'node:assert/strict'
import {mkdtemp,readFile,realpath,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue,until} from '../helpers/windows.mjs'

const port=9443
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-actions-'))
const executable=await realpath(process.execPath)
const role=name=>'[data-role="'+name+'"]'
const param=key=>'[data-param="'+key+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
const file=name=>path.join(home,name)
const marker=name=>readFile(file(name),'utf8')
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value,event){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value,event),value)
}
async function create(tool){
  await click(role('macro-new'))
  await click(role('macro-add'))
  await click('[data-macro-tool="'+tool+'"]')
}
async function run(){
  await ui('window.completed=null;true')
  await click(role('macro-run'))
  const prompt=await wait(el('.mc-prompt pre')+'?.textContent || (window.completed && "missing prompt")')
  assert.notEqual(prompt,'missing prompt',await ui(status+'.textContent'))
  return prompt
}
async function finish(expected='success'){
  const result=await wait('window.completed')
  assert.equal(await ui(status+'.dataset.state'),expected,await ui(status+'.textContent'))
  return result
}
async function program(script,controlled){
  await create('run_program')
  await fill(param('executable'),executable)
  await fill(param('cwd'),home)
  await fill(param('arguments'),JSON.stringify(['-e',script]))
  if(controlled)await fill(param('wait'),'true')
}
const child=[
  "const fs=require('node:fs')",
  "fs.writeFileSync('started.txt',String(process.pid))",
  "const timer=setInterval(()=>{if(fs.existsSync('release.txt')){fs.writeFileSync('done.txt','ok');clearInterval(timer)}},50)",
  "setTimeout(()=>process.exit(),15000).unref()"
].join(';')
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>{window.completed=detail}))")
  await create('read_clipboard')
  assert.match(await run(),/剪贴板/)
  await click(role('macro-deny'))
  await finish('error')
  console.log('PASS clipboard preview requires approval before reading')

  await create('wait_condition')
  const picker=role('flow-probe')
  const probes=await ui('Array.from('+el(picker)+'.options,option=>option.value)')
  for(const tool of ['window_exists','clipboard_has_text','file_info'])assert.ok(probes.includes(tool),tool)
  await fill(picker,'file_info','change')
  const sample=file('sample.txt')
  await fill(role('flow-probe-fields')+' '+param('path'),sample)
  await click('[data-branch="matched"] > .mc-list > '+role('macro-branch-add'))
  await click('[data-macro-tool="return"]')
  await click(role('return-bind'))
  await fill(role('return-value'),'检测结果.bytes')
  assert.ok((await run()).includes(sample))
  await click(role('macro-once'))
  await wait(el('.mc-prompt pre')+'?.textContent || window.completed')
  assert.equal(await ui('!!window.completed'),false,'a missing file must not match')
  await writeFile(sample,'hello')
  await click(role('macro-once'))
  assert.equal(JSON.parse((await finish()).returnValue),5)
  console.log('PASS window, clipboard and file probes, file wait and typed sample')

  await program("process.stdin.pipe(process.stdout)",true)
  await fill(param('stdin'),'输入 OK')
  await fill(role('macro-variable'),'进程')
  await click(role('macro-add'))
  await click('[data-macro-tool="return"]')
  await click(role('return-bind'))
  await fill(role('return-value'),'进程.stdout')
  const prompt=await run()
  assert.ok(prompt.includes(executable)&&prompt.includes('process.stdin')&&prompt.includes('输入 OK'))
  await click(role('macro-once'))
  assert.equal(JSON.parse((await finish()).returnValue),'输入 OK')
  console.log('PASS confirmed executable, arguments, UTF-8 stdin and captured stdout')

  await program(child,true)
  assert.match(await run(),/等待结束/)
  await click(role('macro-once'))
  const pid=Number(await until('controlled child started',()=>marker('started.txt')))
  assert.ok(Number.isSafeInteger(pid)&&pid>0)
  await click(role('macro-stop'))
  await finish('stopped')
  await until('controlled child stopped',()=>{
    try{process.kill(pid,0);return false}catch(error){return error.code==='ESRCH'}
  },3000)
  await rm(file('started.txt'))
  console.log('PASS Stop terminates the controlled child')

  await program(child,false)
  assert.match(await run(),/独立运行/)
  await click(role('macro-once'))
  await finish()
  await until('independent child started',()=>marker('started.txt'))
  assert.ok(await app.close(),'expected a graceful exit')
  app=undefined
  await writeFile(file('release.txt'),'release')
  assert.equal(await until('independent program survived exit',()=>marker('done.txt'),3000),'ok')
  console.log('PASS independent program survives workbench exit')
}catch(error){
  if(app)console.error(await ui(status+'?.textContent').catch(()=>null))
  throw error
}finally{
  await writeFile(file('release.txt'),'release').catch(()=>{})
  await app?.close()
  await rm(home,{recursive:true,force:true,maxRetries:12,retryDelay:100})
}
