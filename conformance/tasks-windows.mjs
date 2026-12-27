// Isolated WebView and workers. Shared waits keep identical instances alive
// until explicitly cancelled, independent of UI and process startup speed.
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from './windows.mjs'

const port=9402
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-tasks-'))
const library=path.join(home,'macros','library.json')
const macro=(id,name,steps)=>({kind:'macro',id,name,parent:null,steps})
const ref=name=>({$var:name})
const spawn=(id,saveAs,detached=false)=>({kind:'call',id,macroId:'hold',mode:'async',detached,args:{},saveAs})
const gate={kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}
const done=value=>({kind:'return',id:'done',value})
const payload={total:42,flags:[false,null]}
const ask=(id,expr)=>({...spawn(id,id),macroId:'tool',args:{算式:expr}})
const items=[
  macro('edit','汇总结果',[spawn('seed','备用任务')]),
  macro('calc','计算小计',[done(payload)]),
  macro('batch','批量处理',[spawn('first','任务甲'),spawn('second','任务乙'),spawn('third','任务丙',true),gate]),
  macro('hold','等待放行',[{...gate,breakpoint:true}]),
  macro('policies','连续授权',[
    {id:'calc',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression:'6 * 7'}},
    {id:'delay',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:10}}
  ]),
  macro('ask','并行确认',[ask('one','14 * 3'),ask('two','19 * 2')]),
  macro('tool','计算并返回',[
    {id:'calc',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',
      args:{expression:ref('参数.算式')},saveAs:'计算结果'},
    done(ref('计算结果.value'))
  ]),
  macro('timeout','限时等待',[spawn('start','任务'),{id:'wait',kind:'task',op:'wait',taskId:ref('任务'),timeoutMs:250}]),
  macro('background','启动后返回',[spawn('start','任务'),{id:'query',kind:'task',op:'query',taskId:ref('任务'),saveAs:'详情'},done(ref('详情'))]),
  macro('publish','启动并共享',[spawn('launch','任务'),
    {id:'publish',kind:'variable',scope:'shared',name:'后台任务',op:'set',value:ref('任务')}]),
  macro('takeover','接手子任务',[
    {id:'query',kind:'task',op:'query',taskId:ref('共享.后台任务'),saveAs:'详情'},
    {id:'cancel',kind:'task',op:'stop',taskId:ref('共享.后台任务'),saveAs:'已请求'},
    done([ref('详情.id'),ref('详情.status'),ref('已请求')])])
]
const role=name=>'[data-role="'+name+'"]'
const card=name=>'[data-action="'+name+'"]'+(name==='call'?':not([data-node-id="seed"])':'')
const field=(action,name)=>card(action)+' '+role(name)
const row=id=>'[data-task-id="'+id+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function select(id){
  const target='[data-macro-id="'+id+'"]'
  await click(target)
  await wait(el(target)+'.ariaCurrent==="true"')
}
async function add(name){
  await click(role('macro-add'))
  await click('[data-macro-tool="'+name+'"]')
}
async function fill(selector,value,event='input'){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value,event),value)
}
async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await select('edit')
  await add('call')
  await fill(field('call','call-target'),'calc','change')
  await fill(field('call','call-mode'),'async','change')
  await click(field('call','call-detached'))
  await fill(field('call','macro-variable'),'计算任务')
  for(const [op,output] of [['wait','小计'],['query','详情'],['stop','已请求']]){
    const action='task-'+op
    await add(action)
    const input=field(action,'task-id')
    assert.equal(await ui(el(input)+'.value'),'计算任务')
    if(op==='stop')await fill(input,'备用任务')
    if(op==='wait')await fill(role('task-timeout'),'12000')
    await fill(field(action,'macro-variable'),output)
  }
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  const runtime=path.join(home,'runtime')
  assert.ok((await readdir(runtime)).length>0)
  assert.equal((await app.close())?.code,0)
  app=undefined
  assert.deepEqual(await readdir(runtime),[],'normal shutdown left plugin instance directories')
  const book=JSON.parse(await readFile(library,'utf8'))
  const steps=book.items.find(m=>m.id==='edit').steps
  const [,call,join,query,stop]=steps
  assert.deepEqual([call.macroId,call.mode,call.detached,call.saveAs],['calc','async',true,'计算任务'])
  assert.deepEqual([join,query,stop].map(n=>[n.kind,n.op,n.taskId,n.saveAs]),[
    ['task','wait',ref('计算任务'),'小计'],['task','query',ref('计算任务'),'详情'],['task','stop',ref('备用任务'),'已请求']
  ])
  assert.equal(join.timeoutMs,12000)
  steps.push(done([ref('小计'),ref('详情'),ref('已请求')]))
  await writeFile(library,JSON.stringify(book))
  app=await launch({home,port})
  await select('edit')
  for(const action of ['call','task-wait','task-query','task-stop']){
    const toggle=field(action,'macro-expand')
    if(await ui(el(toggle)+'.ariaExpanded!=="true"'))await click(toggle)
    if(action==='call'){
      assert.equal(await ui(el(field(action,'call-mode'))+'.value'),'async')
      assert.equal(await ui(el(field(action,'call-detached'))+'.checked'),true)
    }else{
      assert.equal(await ui(el(field(action,'task-id'))+'.value'),action==='task-stop'?'备用任务':'计算任务')
      if(action==='task-wait')assert.equal(await ui(el(role('task-timeout'))+'.value'),'12000')
    }
  }
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.task',({detail})=>trace.tasks.push(detail))
    runtimeEvents.addEventListener('macro.step',({detail:{id,nodeId,step}})=>{
      if(nodeId==='gate'&&step.state==='running')trace.ready.push(id)
    })
    runtimeEvents.addEventListener('macro.done',({detail})=>trace.done[detail.id]=detail)
  })`)
  console.log('PASS async calls and task actions saved and restored')
}
async function run(id,count){
  await select(id)
  await ui('window.trace={tasks:[],done:{},ready:[]};true')
  await click(role('macro-run'))
  return wait('trace.tasks.length==='+count+' && trace.tasks')
}
const finished=id=>wait('trace.done['+JSON.stringify(id)+']')
const running=id=>wait(el(row(id))+'?.dataset.state==="running"')
async function stopped(id){
  assert.equal((await finished(id)).cancelled,true)
  await wait(el(row(id))+'?.dataset.state==="stopped"')
}
async function panel(){
  const tasks=await run('batch',3)
  const [a,b,c]=tasks.map(t=>t.id),parent=tasks[0].parentId
  assert.equal(new Set([parent,a,b,c]).size,4)
  await wait('trace.ready.length===4')
  assert.deepEqual((await ui('trace.ready')).sort(),[parent,a,b,c].sort())
  await click(role('macro-tasks'))
  await wait(el(role('macro-task-panel'))+'?.open')
  await running(parent)
  for(const task of tasks){
    assert.deepEqual([task.parentId,task.macroId,task.detached],[parent,'hold',task.id===c])
    await running(task.id)
    const data=await ui('({...'+el(row(task.id))+'.dataset})')
    assert.equal(data.parentId,parent)
    assert.equal(data.detached,String(task.detached))
    assert.ok(await ui(el(row(task.id))+'.innerText.includes('+JSON.stringify(task.saveAs)+')'))
  }
  const output=path.join(root,'dist','screenshots')
  await mkdir(output,{recursive:true})
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(output,'macro-tasks.png'),Buffer.from(result.data,'base64'))
  await click(row(a)+' '+role('task-stop'))
  await stopped(a)
  for(const id of [parent,b,c])await running(id)
  await click(row(parent)+' '+role('task-stop'))
  await stopped(parent)
  await stopped(b)
  await running(c)
  await click(role('task-stop-all'))
  await stopped(c)
  await click(role('task-close'))
  console.log('PASS concurrent instances, panel hierarchy, selective stop, linked cancellation and detached stop-all')
}
async function results(){
  const [held,calc]=await run('edit',2)
  const parent=await finished(calc.parentId)
  assert.equal(parent.returned,true,parent.error)
  const [value,info,requested]=JSON.parse(parent.returnValue)
  assert.deepEqual(value,payload)
  assert.deepEqual([info.id,info.status,info.result],[calc.id,'success',payload])
  assert.equal(requested,true)
  assert.equal((await finished(held.id)).cancelled,true)
  const [timed]=await run('timeout',1)
  const failed=await finished(timed.parentId)
  assert.equal(failed.cancelled,false)
  assert.match(failed.error,/超时/)
  assert.equal((await finished(timed.id)).cancelled,true)
  const [live]=await run('background',1)
  const current=JSON.parse((await finished(live.parentId)).returnValue)
  assert.deepEqual([current.id,current.status],[live.id,'running'])
  await wait('trace.ready.includes('+JSON.stringify(live.id)+')')
  await click(role('macro-tasks'))
  await running(live.id)
  await click(role('task-stop-all'))
  await stopped(live.id)
  await click(role('task-close'))
  console.log('PASS typed wait/query results, stop action, timeout cascade and continued execution after parent success')
}
async function handoff(){
  await select('publish')
  await ui('window.trace={tasks:[],done:{},ready:[]};true')
  await click(role('macro-debug'))
  const paused=id=>wait(el('[data-node-id="'+id+'"][data-debug-paused=true]')+'?.getClientRects().length')
  await paused('launch')
  assert.equal(await ui(el(role('macro-debug-over'))+'.hidden'),true)
  await click(role('macro-debug-step'))
  await paused('publish')
  const task=await wait('trace.tasks[0]')
  await wait('trace.ready.includes('+JSON.stringify(task.id)+')')
  await click(role('macro-debug-continue'))
  assert.equal((await finished(task.parentId)).error,null)
  await select('takeover')
  await click(role('macro-run'))
  const result=await wait('Object.values(trace.done).find(d=>!'+JSON.stringify([task.id,task.parentId])+'.includes(d.id))')
  assert.equal(result.error,null)
  assert.deepEqual(JSON.parse(result.returnValue),[task.id,'running',true])
  assert.equal((await finished(task.id)).cancelled,true)
  console.log('PASS debug step starts a separate worker, another macro queries and stops it by shared ID')
}
async function delayedStart(){
  await select('hold')
  // Deliver the protocol's timeout notification before the success reply.
  // Keep all worker events, status queries and stop requests on the real host.
  await ui(`window.trace={tasks:[],done:{},ready:[]}
    const originalReceive=window.rmtReceive
    window.rmtReceive=msg=>{
      if(!trace.late&&msg.epoch&&msg.id&&msg.value===null){
        trace.late=msg
        originalReceive({id:msg.id,error:{code:'hostTimeout'}})
        return
      }
      if(trace.late&&msg.id&&msg.value===true)trace.live=true
      originalReceive(msg)
    };true`)
  await click(role('macro-run'))
  await wait('trace.live&&trace.ready.length===1')
  const id=await ui('window.rmtReceive=originalReceive;originalReceive(trace.late);trace.ready[0]')
  await click(role('new-chat'))
  await wait("!document.body.classList.contains('macro-mode')")
  await ui("document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));true")
  await click(role('macro-tasks'))
  await running(id)
  await click(row(id)+' '+role('task-stop'))
  await stopped(id)
  await click(role('task-close'))
  console.log('PASS delayed startup stays controllable and chat Escape leaves the macro running')
}
async function policies(){
  await select('policies')
  await click(role('macro-triggers'))
  await click('#macro-triggers .mt-permissions summary')
  const selector=name=>el(role('trigger-policy')+'[data-tool="'+name+'"]')
  const calc=selector('calculate'),delay=selector('wait')
  for(const [first,second] of [['prompt','deny'],['inherit','inherit']]){
    await ui(`for(const [s,value] of [[${calc},'${first}'],[${delay},'${second}']]){
      s.value=value;s.dispatchEvent(new Event('change'))
    }true`)
    await wait(`!${el(role('tool-refresh'))}.disabled && ${calc}?.value==='${first}' && ${delay}?.value==='${second}' && !${delay}.disabled`)
  }
  await click(role('trigger-cancel'))
  console.log('PASS two consecutive tool permission changes saved in order')
}
async function approvals(){
  await select('ask')
  await click(role('macro-triggers'))
  await click('#macro-triggers .mt-permissions summary')
  const policy=role('trigger-policy')+'[data-tool="calculate"]'
  await fill(policy,'prompt','change')
  await wait('!'+el(role('tool-refresh'))+'.disabled && '+el(policy)+'.value==="prompt"')
  await click(role('trigger-cancel'))
  const [first,second]=await run('ask',2)
  assert.equal((await finished(first.parentId)).error,null)
  await click(role('macro-tasks'))
  for(const task of [first,second])await wait(el(row(task.id))+'?.dataset.state==="approval"')
  assert.ok(await ui(el(row(first.id)) + '.innerText.includes("14 * 3")'))
  assert.ok(await ui(el(row(second.id)) + '.innerText.includes("19 * 2")'))
  await click(row(first.id)+' '+role('task-allow'))
  assert.equal(JSON.parse((await finished(first.id)).returnValue),42)
  assert.equal(await ui(el(row(second.id))+'.dataset.state'),'approval')
  await click(row(second.id)+' '+role('task-deny'))
  const denied=await finished(second.id)
  assert.ok(denied.error&&!denied.cancelled)
  await wait(el(row(second.id))+'?.dataset.state==="error"')
  await click(role('task-close'))
  console.log('PASS async arguments and independent approvals for two instances after parent completion')
}
try{
  await prepare()
  await panel()
  await results()
  await handoff()
  await delayedStart()
  await policies()
  await approvals()
}catch(error){
  if(app)console.error(await ui('['+el(role('macro-status'))+'?.textContent,document.querySelector(".toast")?.textContent,window.trace]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-tasks-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
