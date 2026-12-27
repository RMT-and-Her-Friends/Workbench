// Real macro worker and UI Automation provider, no AI or physical input.
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {getTargets,launch,root,sleep,until} from './windows.mjs'

const port=9404
const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-uia-'))
const home=path.join(temp,'profile')
const title='RMT UIA '+randomUUID()
const secret=randomUUID()
const text='若梦兔 42'
const signals=[]
let fixture,app

async function receiver(){
  const framework=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319')
  const exe=path.join(temp,'UiaReceiver.exe')
  execFileSync(path.join(framework,'csc.exe'),['/nologo','/target:winexe','/out:'+exe,
    '/lib:'+path.join(framework,'WPF'),
    '/reference:WindowsBase.dll,PresentationCore.dll,PresentationFramework.dll,System.Xaml.dll,UIAutomationTypes.dll',
    path.join(root,'conformance','UiaReceiver.cs')],{windowsHide:true,timeout:15000})
  fixture=spawn(exe,[title,secret],{stdio:['ignore','pipe','inherit']})
  createInterface({input:fixture.stdout}).on('line',line=>signals.push(line))
  await until('WPF receiver',()=>signals.length||fixture.exitCode!==null)
  assert.equal(signals.shift(),'READY')
}

const tool=(rawName,args={})=>({id:randomUUID(),kind:'tool',plugin:'rmt-uia',server:'uia',
  rawName,title:rawName,args:{window_id:{$window:title},...args}})
const macro=(name,...steps)=>({id:randomUUID(),kind:'macro',name,parent:null,steps})
const button={name:'Apply',control_type:'Button'}
const scoped={...button,parent_name:'Destination',parent_id:'second'}
const inspect=macro('检查控件树',tool('find_control',scoped),
  tool('find_control',{...scoped,parent_id:'first'}),tool('find_control',{automation_id:'secret'}))
const denied=macro('拒绝调用',tool('invoke_control',scoped))
const actions=macro('写入并调用',tool('set_control_value',{automation_id:'message',control_type:'Edit',value:text}),
  tool('invoke_control',scoped))
const failures=[
  [macro('同名查找',tool('find_control',button)),/多个控件/],
  [macro('同名调用',tool('invoke_control',button)),/多个控件/],
  [macro('不存在',tool('invoke_control',{automation_id:'absent'})),/未找到/],
  [macro('禁用按钮',tool('invoke_control',{automation_id:'disabled'})),/禁用/],
  [macro('只读输入框',tool('set_control_value',{automation_id:'locked',value:'blocked'})),/只读/],
  [macro('密码框',tool('set_control_value',{automation_id:'secret',value:'blocked'})),/未找到/]
]

const ui=expression=>app.main.eval(expression)
async function click(selector){
  const el='document.querySelector('+JSON.stringify(selector)+')'
  await app.main.wait(el+'?.getClientRects().length && !'+el+'.disabled && !'+el+'.closest("[inert]")')
  await ui(el+'.click();true')
}
async function picker(){
  await click('[data-macro-id="'+actions.id+'"]')
  const card='[data-action=invoke_control]'
  const pick=card+' [data-role=macro-pick-control]'
  await app.main.wait('document.querySelector("'+card+'")')
  if(!await ui('document.querySelector("'+pick+'")?.getClientRects().length'))
    await click(card+' [data-role=macro-expand]')
  await ui('window.trace={events:[]};true')
  await click(pick)
  for(const name of ['list_windows','list_controls']){
    await app.main.wait('trace.events.at(-1)?.step.name==="'+name+'" && trace.events.at(-1)?.step.state==="approval"')
    await click('[data-role=macro-once]')
  }
  const search='#macro-pop[open] [data-role=macro-control-search]'
  const options='#macro-pop[open] [data-role=macro-control-option]'
  await app.main.wait('document.querySelector("'+search+'")?.getClientRects().length')
  // The picker receives all entries. A normal run's display preview can be clipped.
  const tree=await ui('trace.events.find(e=>Array.isArray(e.controls))')
  assert.equal(tree.truncated,false)
  const buttons=tree.controls.filter(c=>c.control_type==='Button'&&c.name==='Apply')
  assert.deepEqual(buttons.map(c=>c.automation_id).sort(),['firstButton','secondButton'])
  assert.equal(tree.controls.find(c=>c.automation_id==='disabled')?.enabled,false)
  assert.equal(tree.controls.find(c=>c.automation_id==='message')?.can_set_value,true)
  assert.equal(tree.controls.find(c=>c.automation_id==='ready')?.checked,true)
  assert.equal(tree.controls.find(c=>c.automation_id==='locked')?.can_set_value,false)
  assert.ok(!tree.controls.some(c=>c.automation_id==='secret'||c.name==='Secret'))
  assert.ok(!JSON.stringify(tree).includes(secret))
  assert.ok(await ui('document.querySelector("'+options+'[data-automation-id=disabled]").disabled'))
  assert.equal(await ui('!!document.querySelector("'+options+'[data-automation-id=secret]")'),false)
  if(process.env.RMT_UIA_SHOTS==='1'){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','uia-picker.png'),Buffer.from(result.data,'base64'))
  }
  await ui('(()=>{const s=document.querySelector("'+search+'");s.value="secondButton";s.dispatchEvent(new Event("input"))})()')
  assert.equal(await ui('document.querySelectorAll("'+options+':not([hidden])").length'),1)
  await click(options+'[data-automation-id=secondButton]')
  await app.main.wait('document.querySelector("'+card+' [data-param=automation_id]")?.value==="secondButton"')
  for(const [key,value] of Object.entries(scoped))
    assert.equal(await ui('document.querySelector("'+card+' [data-param='+key+']").value'),value)
  assert.ok(await ui('document.querySelector("'+card+'").scrollWidth<=document.querySelector("'+card+'").clientWidth'))
  assert.deepEqual(signals,[])
  console.log('PASS UIA picker, filtering, disabled states and exact selector binding without input')
}
async function run(item,expectedError){
  await click('[data-macro-id="'+item.id+'"]')
  await ui('window.trace={events:[]};true')
  await click('[data-role=macro-run]')
  const prompts=[]
  const start=Date.now()
  for(;;){
    assert.equal(fixture.exitCode,null,'private test window exited')
    const {done,prompt,name,status}=await ui(`({
      done:trace.done,
      name:trace.events.at(-1)?.step.name,
      prompt:document.querySelector('.mc-prompt:has([data-role=macro-once]):not(:has([inert]))')?.textContent,
      status:document.querySelector('[data-role=macro-status]')?.textContent
    })`)
    if(done)break
    assert.ok(Date.now()-start<20000,'timeout: '+item.name+' '+status)
    if(!prompt){await sleep(50);continue}
    assert.ok(prompts.length<=item.steps.length,'too many permission requests')
    if(name!=='list_windows'){
      assert.ok(item.steps.some(step=>step.rawName===name),name)
      assert.ok(prompt.includes(title),'missing private window title in '+name+' permission')
    }
    prompts.push(name)
    await click(item===denied&&name==='invoke_control'?'[data-role=macro-deny]':'[data-role=macro-once]')
  }
  const trace=await ui('trace')
  assert.ok(!JSON.stringify(trace).includes(secret),'password appeared in macro events')
  assert.equal(trace.done.cancelled,false)
  if(item===denied){
    assert.ok(prompts.includes('invoke_control'))
    assert.ok(trace.events.some(({step})=>step.name==='invoke_control'&&step.state==='denied'))
    assert.ok(trace.done.error)
  }else if(expectedError)assert.match(trace.done.error,expectedError)
  else assert.equal(trace.done.error,null,item.name+' '+trace.done.error)
  if(item===actions)assert.deepEqual(prompts.filter(n=>n!=='list_windows'),['set_control_value','invoke_control'])
  return trace.events.filter(({step})=>step.state==='success'&&step.name!=='list_windows').map(e=>JSON.parse(e.result))
}

try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.join(home,'macros'),{recursive:true})
  await writeFile(path.join(home,'macros','library.json'),JSON.stringify({
    version:1,items:[inspect,denied,actions,...failures.map(([item])=>item)]
  }))
  await receiver()
  app=await launch({home,port})
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.step',({detail})=>trace.events.push(detail))
    runtimeEvents.addEventListener('macro.done',({detail})=>{trace.done=detail})
  })`)
  const [hit,mismatch,password]=await run(inspect)
  assert.equal(hit.found,true)
  assert.equal(hit.automation_id,'secondButton')
  assert.equal(hit.parent_id,'second')
  assert.equal(hit.parent_name,'Destination')
  assert.deepEqual(mismatch,{found:false})
  assert.deepEqual(password,{found:false})
  console.log('PASS UIA control tree, parent scope, mismatched parents and password exclusion')
  await picker()
  await run(denied)
  for(const [item,error] of failures)await run(item,error)
  assert.deepEqual(signals,[])
  console.log('PASS rejected permission, ambiguous, missing, disabled and password targets')
  const [edit,invoke]=await run(actions)
  assert.equal(edit.updated,true)
  assert.equal(invoke.invoked,true)
  await until('WPF edit and invocation',()=>signals.includes('CLICK second'))
  assert.deepEqual(signals,['TEXT '+Buffer.from(text).toString('base64'),'CLICK second'])
  console.log('PASS real WPF Unicode edit and scoped button click')
}finally{
  if(fixture&&fixture.exitCode===null)fixture.kill()
  try{await app?.close()}finally{
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-uia-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
