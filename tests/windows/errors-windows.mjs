// Isolated editor, workers and MCP tools. Image searches use generated files only.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import {once} from 'node:events'
import os from 'node:os'
import path from 'node:path'
import {policySource,promptMacroTools,trustFixtureMacro,getTargets,launch,replaceTestFrame,setValue} from '../helpers/windows.mjs'

const port=9403
const temp=await mkdtemp(path.join(os.tmpdir(),'rmt-errors-'))
const home=path.join(temp,'profile'),library=path.join(createMacroStore(home),'library.json')
const frame=path.join(temp,'frame.png'),template=path.join(temp,'marker.png')
const macro=(id,name,steps)=>({kind:'macro',id,name,parent:null,steps})
const ref=name=>({$var:name})
const guard=(id,body,caught=[],cleanup=[])=>({kind:'try',id,body,catch:caught,finally:cleanup})
const basic=(id,rawName,args,failure)=>({kind:'tool',id,plugin:'rmt-basic',server:'basic',rawName,args,failure})
const bad=(id,failure)=>basic(id,'calculate',{expression:'1/0'},failure)
const call=(id,macroId)=>({kind:'call',id,macroId,args:{}})
const done=(id,value)=>({kind:'return',id,value})
const set=(id,scope,name,value)=>({kind:'variable',id,scope,name,op:'set',value})
const errorFields=['message','nodeId','timeout','attempts'].map(k=>ref('错误.'+k))
const items=[
  macro('edit','图像重试',[]),
  macro('leaf','子宏计算',[bad('divide',{retries:2,delayMs:20})]),
  macro('middle','清理后抛出',[guard('inner',[call('invoke','leaf')],[],[
    set('cleanChild','shared','子宏清理',true)
  ])]),
  macro('outer','捕获子宏异常',[
    set('init','local','来源','外层'),
    guard('outerTry',[set('shadow','local','来源','尝试'),call('nested','middle'),done('badBody',false)],[
      {...set('capture','macro','详情',[...errorFields,ref('局部.来源')]),breakpoint:true},
      set('shadowAgain','local','来源','捕获')
    ],[{...set('cleanParent','macro','清理来源',ref('局部.来源')),breakpoint:true}]),
    done('result',[ref('宏.详情'),ref('共享.子宏清理'),ref('宏.清理来源'),ref('局部.来源')])
  ]),
  macro('ignore','忽略失败',[
    {...bad('ignored',{retries:1,delayMs:20,ignore:true}),saveAs:'计算结果'},
    done('result',[ref('计算结果'),42])
  ]),
  macro('timeout','动作超时',[
    guard('timed',[basic('sleep','wait',{milliseconds:5000},{timeoutMs:150})],
      [done('caught',errorFields)],[set('cleanup','shared','已清理',true)]),
    done('unexpected',false)
  ]),
  macro('check','读取清理结果',[done('result',ref('共享.已清理'))]),
  macro('stop','重试时停止',[
    guard('stopping',[bad('failed',{retries:1,delayMs:30000})],
      [done('badCatch',false)],[set('badCleanup','shared','已清理',false)]),
    done('badNext',false)
  ]),
  macro('deny','拒绝授权',[
    guard('approval',[basic('ask','calculate',{expression:'6 * 7'},{retries:2,delayMs:20,ignore:true})],
      [done('badCatch',false)]),done('badNext',false)
  ])
]
const role=name=>'[data-role="'+name+'"]'
const branch=name=>'[data-branch="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const imageField=name=>branch('body')+' '+role(name)
let app,page,hit
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function workspace(id){
  page=await app.main.workspace('rmt-'+id)
  await wait(el(role('home-macro-new'))+'?.disabled===false')
  if(await ui('document.body.classList.contains("collapsed")'))await click(role('sidebar-toggle'))
}
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value,event='input'){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(page,selector,value,event),value)
}
async function select(id){
  const row='[data-macro-id="'+id+'"]'
  await click(row)
  await wait(el(row)+'.ariaCurrent==="true"')
}
async function policy(name,value){
  const source=value==='deny'?'global':await policySource(app.main)
  await app.main.eval(`import('./protocol.js').then(async({request})=>{
    const catalog=await request('tools.catalog')
    const tool=catalog.tools.find(t=>t.name===${JSON.stringify(name)})
    const {stamp}=catalog.plugins.find(p=>p.name===tool.plugin)
    const result=await request('tools.policy',{source:${JSON.stringify(source)},mode:${JSON.stringify(value)},plugin:tool.plugin,stamp,tool:tool.policyKey,definition:tool.definition})
    const {publishCatalog}=await import('./plugin-runtime.js')
    publishCatalog(result)
  })`)
}
async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(library),{recursive:true})
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await workspace('macro')
  const [red,blue]=await ui(`['#ff0000','#0000ff'].map(color=>{
    const c=document.createElement('canvas'),g=c.getContext('2d')
    c.width=c.height=12;g.fillStyle=color;g.fillRect(0,0,12,12)
    return c.toDataURL().split(',')[1]
  })`)
  hit=red
  await writeFile(template,hit,'base64')
  await replaceTestFrame(frame,blue)
  await policy('find_image','approve')
  await trustFixtureMacro(ui,'edit')
  await select('edit')
  await click(role('macro-add'))
  await click('[data-macro-tool="try"]')
  assert.equal(await ui(el('[data-kind="try"] strong')+'.textContent'),'异常处理')
  const numbers={retries:'2',delay:'1000',timeout:'5000'}
  for(const [key,label] of [['body','尝试'],['catch','捕获异常'],['finally','最终执行']]){
    const area=branch(key)
    assert.ok(await ui(el(area)+'.textContent.includes("'+label+'")'))
    await click(area+' > .mc-list > '+role('macro-branch-add'))
    if(key==='body'){
      await click('[data-macro-tool="find_image"]')
      await fill(area+' [data-param="path"]',frame)
      await fill(area+' [data-param="template_path"]',template)
      await click(imageField('macro-failure'))
      for(const [name,value] of Object.entries(numbers))await fill(imageField('failure-'+name),value)
      for(const flag of ['ignore','match','unknown'])await click(imageField('failure-'+flag))
    }else{
      await click('[data-macro-tool="calculate"]')
      await fill(area+' [data-param="expression"]',key==='catch'?'1':'2')
    }
  }
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await app.close()
  app=undefined
  const book=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const [node]=book.items.find(m=>m.id==='edit').steps
  assert.deepEqual([node.kind,node.body[0].rawName,node.catch[0].args.expression,node.finally[0].args.expression],
    ['try','find_image','1','2'])
  assert.deepEqual(node.body[0].failure,{retries:2,delayMs:1000,timeoutMs:5000,ignore:true,continueOnUnknown:true,requireMatch:true})
  app=await launch({home,port})
  await workspace('macro')
  for(const item of items)await trustFixtureMacro(ui,item.id)
  await select('edit')
  const toggle=imageField('macro-expand')
  if(await ui(el(toggle)+'.ariaExpanded!=="true"'))await click(toggle)
  if(!await ui(el(imageField('macro-failure'))+'.parentElement.open'))await click(imageField('macro-failure'))
  for(const [name,value] of Object.entries(numbers))assert.equal(await ui(el(imageField('failure-'+name))+'.value'),value)
  for(const flag of ['ignore','match','unknown'])assert.equal(await ui(el(imageField('failure-'+flag))+'.checked'),true)
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.step',({detail:{nodeId,step}})=>{
      trace.steps.push({nodeId,name:step.name,state:step.state,seq:step.seq})
    })
    runtimeEvents.addEventListener('macro.done',({detail})=>{trace.done=detail})
  })`)
  console.log('PASS saved and restored try branches and tool failure options')
  return node
}
async function run(id,debug=false){
  await select(id)
  await ui('window.trace={steps:[]};true')
  await click(role(debug?'macro-debug':'macro-run'))
}
async function finish(expected='success'){
  const result=await wait('trace.done')
  assert.equal(await ui(el(role('macro-status'))+'.dataset.state'),expected,JSON.stringify(result))
  assert.equal(result.cancelled,expected==='stopped')
  if(['success','ignored','unresolved'].includes(expected))assert.equal(result.error,null)
  if(expected==='error')assert.ok(result.error)
  return result.returned?JSON.parse(result.returnValue):undefined
}
async function counts(expected){
  const steps=await ui('trace.steps')
  for(const [name,count] of Object.entries(expected)){
    assert.equal(new Set(steps.filter(s=>s.name===name).map(s=>s.seq)).size,count,name)
  }
}
const retrying=()=>wait('trace.steps.some(s=>s.name==="retry"&&s.state==="running")')
async function recovery(node){
  await run('edit')
  await retrying()
  await replaceTestFrame(frame,hit)
  await finish()
  await counts({try:1,catch:0,finally:1,ignore:0,calculate:1})
  const steps=await ui('trace.steps')
  assert.ok(steps.some(s=>s.name==='find_image'&&s.state==='success'))
  assert.ok(steps.some(s=>s.nodeId===node.finally[0].id&&s.state==='success'))
  console.log('PASS image miss retried until match, catch skipped and finally executed')
}
async function nested(){
  await run('outer',true)
  for(const id of ['capture','cleanParent']){
    await wait(el('.mc-card[data-node-id="'+id+'"][data-debug-paused=true]')+'?.getClientRects().length')
    await click(role('macro-debug-continue'))
  }
  const [[message,...failure],child,cleanup,local]=await finish()
  assert.ok(message)
  assert.deepEqual(failure,['divide',false,3,'外层'])
  assert.deepEqual([child,cleanup,local],[true,'外层','外层'])
  await counts({calculate:3,retry:2,catch:1,finally:2})
  console.log('PASS nested rethrow, original error fields, branch scopes and catch/finally breakpoints')
}
async function results(){
  await run('ignore')
  assert.deepEqual(await finish('ignored'),[null,42])
  assert.deepEqual(await ui('trace.done.outcome'),{ignoredFailures:1,unresolvedEffects:0})
  await counts({calculate:2,retry:1,ignore:1})
  await run('timeout')
  const [message,...failure]=await finish()
  assert.ok(message)
  assert.deepEqual(failure,['sleep',true,1])
  assert.equal(await ui('trace.steps.some(s=>s.nodeId==="unexpected")'),false)
  await run('check')
  assert.equal(await finish(),true)
  console.log('PASS ignored failure stores null, wait times out, return runs finally')
}
async function interruptions(){
  await run('stop')
  await retrying()
  await click(role('macro-stop'))
  assert.equal(await finish('stopped'),undefined)
  await counts({calculate:1,retry:1,catch:0,finally:0,return:0})
  await promptMacroTools(app.main,'rmt-basic','calculate')
  await run('deny')
  await click(role('macro-deny'))
  assert.equal(await finish('error'),undefined)
  await counts({retry:0,ignore:0,catch:0,return:0})
  console.log('PASS stop interrupts retry delay, refusal bypasses retry, ignore and catch')
}
// A fresh profile keeps the automatic trigger and the temporary policy change
// isolated from the manual tests. The server deliberately leaves a body open.
async function verifyBoundaries(){
  await app.close()
  app=undefined
  const home=path.join(temp,'authority')
  let received=0
  const server=createServer((_,res)=>{received++;res.writeHead(200);res.write('partial')})
  try{
    server.listen(0,'127.0.0.1')
    await once(server,'listening')
    const url='http://127.0.0.1:'+server.address().port+'/deadline'
    const auto=macro('auto','运行中撤销授权',[
      basic('before','wait',{milliseconds:1800}),
      basic('compute','calculate',{expression:'2+3'},{retries:2,delayMs:0,ignore:true}),
      done('after',42)
    ])
    auto.triggers=[{kind:'interval',id:'auto-interval',seconds:3,enabled:true}]
    const http=macro('http','服务超时',[guard('guard',[
      {kind:'tool',id:'net',plugin:'rmt-http',server:'http',rawName:'http_request',args:{url,timeout_ms:250},
        failure:{retries:2,delayMs:10,ignore:true}}
    ],[done('caught',errorFields)])])
    await mkdir(createMacroStore(home),{recursive:true})
    await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items:[auto,http]}))
    app=await launch({home,port})
    await workspace('macro')
    await trustFixtureMacro(ui,'http')
    await promptMacroTools(app.main,'rmt-http','http_request')
    await ui(`import('./protocol.js').then(({runtimeEvents})=>{
      window.trace={steps:[]}
      runtimeEvents.addEventListener('macro.step',({detail:{nodeId,step}})=>{
        trace.steps.push({nodeId,name:step.name,state:step.state,seq:step.seq})
      })
      runtimeEvents.addEventListener('macro.done',({detail})=>{trace.done=detail})
    })`)
    await trustFixtureMacro(ui,'auto')
    await wait('trace.steps.some(s=>s.nodeId==="before"&&s.state==="running")')
    await policy('calculate','deny')
    const end=await wait('trace.done')
    assert.ok(end.error&&!end.returned)
    await counts({calculate:1,retry:0,ignore:0,return:0})
    await select('http')
    await click(role('macro-pause'))
    console.log('PASS automatic revocation bypasses retries, ignore and subsequent return')
    await run('http')
    await click(role('macro-once'))
    const [message,...failure]=await finish('unresolved')
    assert.ok(message)
    assert.deepEqual(failure,['net',true,1])
    assert.equal(received,1)
    assert.deepEqual(await ui('trace.done.outcome'),{ignoredFailures:0,unresolvedEffects:1})
    await counts({http_request:1,retry:0,ignore:0,catch:1})
    console.log('PASS one HTTP request despite retries, caught timeout stays unresolved in the editor and final report')
  }finally{
    server.closeAllConnections()
    server.close()
  }
}
try{
  const node=await prepare()
  await recovery(node)
  await nested()
  await results()
  await interruptions()
  await verifyBoundaries()
}catch(error){
  if(app)console.error(await ui('['+el(role('macro-status'))+'?.textContent,document.querySelector(".toast")?.textContent,window.trace]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-errors-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
