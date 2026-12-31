// Real editor and workers in an isolated profile. Only variables, calls and returns.
import {macroWorkspace,checkTriggerSummary} from '../helpers/macro-policy.mjs'
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,reviewShot,root,setValue,trustFixtureMacro} from '../helpers/windows.mjs'

const port=9401
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-calls-'))
const library=path.join(createMacroStore(home),'library.json')
const variable=(id,op,value)=>({kind:'variable',id,scope:'macro',name:'金额',op,value})
const done=id=>({kind:'return',id,value:{$var:'宏.金额'}})
const items=[
  {kind:'macro',parent:null,id:'parent',name:'汇总',steps:[variable('initial','set',40)]},
  {kind:'macro',parent:null,id:'copy',name:'计算小计',steps:[{kind:'comment',id:'old',note:'这个是旧版本'}]},
  {kind:'macro',parent:null,id:'child',name:'计算小计',steps:[
    variable('base','set',{$var:'参数.原价'}),
    variable('extra','add',{$var:'参数.运费'}),
    done('subtotal')
  ]}
]
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
const call='[data-action="call"]'
const stack=el(role('macro-debug-stack'))
let page,app
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value,event='input'){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(page,selector,value,event),value)
}
async function open(){
  app=await launch({home,port})
  page=await macroWorkspace(app)
  const row='[data-macro-id="parent"]'
  await click(row)
  await wait(el(row)+'.ariaCurrent==="true"')
}
async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  await open()
  await click(role('macro-add'))
  await click('[data-macro-tool="call"]')
  const labels=await ui('[...'+el(role('call-target'))+'.options].filter(o=>o.value).map(o=>o.text)')
  assert.deepEqual(labels,['计算小计 · copy','计算小计 · child'])
  await click(role('call-preview'))
  assert.match(await ui(el('.mc-call-preview')+'.textContent'),/这个是旧版本/)
  await fill(role('call-preview-choice'),'child','change')
  assert.equal(await ui(el('.mc-call-preview')+'.childElementCount'),3)
  await reviewShot(app,'12-call')
  await click(role('call-preview-close'))
  assert.equal(await ui(el(role('call-target'))+'.value'),'')
  await click(role('call-preview'))
  await fill(role('call-preview-choice'),'child','change')
  await click(role('call-preview-use'))
  assert.equal(await ui(el(role('call-target'))+'.value'),'child')
  console.log('PASS same-path macros have distinct IDs, preview is read-only and selection is explicit')
  await click(role('call-add'))
  await fill(role('call-name'),'原价')
  await click(role('call-bind'))
  await fill(role('call-value'),'宏.金额')
  await click(role('call-add'))
  await fill('.mc-call-row:last-child '+role('call-name'),'运费')
  await fill('.mc-call-row:last-child '+role('call-value'),'2')
  await fill(call+' '+role('macro-variable'),'小计')
  await click(call+' '+role('macro-breakpoint'))
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await app.close()
  app=undefined

  const book=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const steps=book.items.find(m=>m.id==='parent').steps
  const node=steps[1]
  assert.equal(node.kind,'call')
  assert.equal(node.macroId,'child')
  assert.equal(node.saveAs,'小计')
  assert.equal(node.breakpoint,true)
  assert.deepEqual(node.args,{原价:{$var:'宏.金额'},运费:2})
  // Both macros use 金额. The parent must still hold 40 when the child returns 42.
  steps.push(variable('combine','add',{$var:'小计'}),done('total'))
  // Repeat IDs at every level to exercise host-side lookup in the current frame.
  const invoke=(macroId,args)=>({kind:'call',id:'same',macroId,args,saveAs:'answer'})
  const answer={kind:'return',id:'done',value:{$var:'answer'}}
  book.items.push(
    {id:'outer',kind:'macro',name:'外层',steps:[{...invoke('middle',{式子:'7 * 9'}),breakpoint:true},answer]},
    {id:'middle',kind:'macro',name:'中层',steps:[invoke('leaf',{输入:{$var:'参数.式子'}}),answer]},
    {id:'leaf',kind:'macro',name:'内层',steps:[
      {id:'same',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',
        args:{expression:{$var:'参数.输入'}},saveAs:'answer',breakpoint:true},
      {...answer,value:{$var:'answer.value'}}
    ]}
  )
  await writeFile(macroFile(home,'library.json'),JSON.stringify(book))
  await open()
  await trustFixtureMacro(ui,'parent')
  await trustFixtureMacro(ui,'outer')
  if(!await ui('!!'+el(role('call-target'))))await click(call+' '+role('macro-expand'))
  assert.equal(await ui(el(role('call-target'))+'.value'),'child')
  assert.equal(await ui(el(call+' '+role('macro-variable'))+'.value'),'小计')
  assert.deepEqual(await ui('[...document.querySelectorAll(".mc-call-row")].map(row=>[row.querySelector("[data-role=call-name]").value,row.querySelector("[data-role=call-value]").value])'),
    [['原价','宏.金额'],['运费','2']])
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.debug',({detail:{state,nodeId,stack}})=>{
      if(state==='paused')window.trace.pauses.push({nodeId,stack:stack||[]})
    })
    runtimeEvents.addEventListener('macro.step',({detail:{nodeId,stack,step}})=>{
      window.trace.steps.push({nodeId,stack:stack||[],state:step.state})
    })
    runtimeEvents.addEventListener('macro.done',({detail})=>{window.trace.done=detail})
  })`)
  console.log('PASS editor saved and restored target, bound and literal arguments, result and breakpoint')
  return node.id
}
async function paused(id){
  await wait(el('.mc-card[data-node-id="'+id+'"][data-debug-paused=true]')+'?.getClientRects().length')
}
async function run(callId,mode){
  const child=[{macroId:'child',name:'计算小计',callId}]
  await ui('window.trace={pauses:[],steps:[]};true')
  await click(role(mode==='ordinary'?'macro-run':'macro-debug'))
  if(mode!=='ordinary'){
    await paused(callId)
    assert.deepEqual(await ui('window.trace.pauses'),[{nodeId:callId,stack:[]}])
    await click(role(mode==='over'?'macro-debug-over':'macro-debug-step'))
    if(mode==='over'){
      await paused('combine')
      assert.deepEqual(await ui('window.trace.pauses.slice(1)'),[{nodeId:'combine',stack:[]}])
    }else{
      await wait(stack+'?.innerText.includes("计算小计")')
      await paused(callId)
      assert.deepEqual(await ui('window.trace.pauses.slice(1)'),[{nodeId:'base',stack:child}])
      const row=await ui(el('.mc-log [data-state="running"]')+'.innerText')
      assert.match(row,/调用宏 · 计算小计/)
      assert.doesNotMatch(row,/返回值|结果/)
      if(mode==='step'){
        const output=path.join(root,'dist','screenshots')
        await mkdir(output,{recursive:true})
        const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
        await writeFile(path.join(output,'macro-calls.png'),Buffer.from(result.data,'base64'))
      }
    }
    await click(role(mode==='stop'?'macro-stop':'macro-debug-continue'))
  }
  const result=await wait('window.trace.done')
  const steps=await ui('window.trace.steps')
  assert.equal(result.cancelled,mode==='stop')
  assert.equal(await ui(status+'.dataset.state'),mode==='stop'?'stopped':'success',await ui(status+'.textContent'))
  if(mode==='stop'){
    assert.equal(result.returned,false)
    assert.ok(!steps.some(s=>['combine','total'].includes(s.nodeId)))
    assert.ok(!steps.some(s=>s.stack.length&&s.state==='success'))
  }else{
    assert.equal(result.returned,true)
    assert.equal(JSON.parse(result.returnValue),82)
    assert.match(await ui(el('.mc-log [data-seq="2"]')+'.textContent'),/返回值\s*42/)
    const success=steps.filter(s=>s.state==='success')
    assert.deepEqual(success.map(s=>s.nodeId),['initial','base','extra','subtotal',callId,'combine','total'])
    for(const s of success)assert.deepEqual(s.stack,['base','extra','subtotal'].includes(s.nodeId)?child:[])
  }
  console.log('PASS synchronous call',mode)
}
async function nested(){
  await click('[data-macro-id="outer"]')
  await click(role('macro-triggers'))
  await checkTriggerSummary(page,[['rmt-basic / calculate','可用']])
  await click(role('trigger-cancel'))
  await ui('window.trace={pauses:[],steps:[]};true')
  await click(role('macro-debug'))
  await paused('same')
  await click(role('macro-debug-over'))
  await wait('window.trace.pauses.length===2')
  assert.deepEqual(await ui('window.trace.pauses[1].stack.map(frame=>frame.macroId)'),['middle','leaf'])
  assert.match(await ui(stack+'.innerText'),/外层.*中层.*内层/)
  await click(role('macro-debug-step'))
  await wait('window.trace.pauses.length===3')
  assert.equal(await ui('window.trace.pauses[2].nodeId'),'done')
  await click(role('macro-debug-continue'))
  assert.equal(JSON.parse((await wait('window.trace.done')).returnValue),63)
  console.log('PASS nested MCP tool, permission list, repeated node IDs and breakpoint inside step over')
}
try{
  const id=await prepare()
  for(const mode of ['ordinary','step','over','stop'])await run(id,mode)
  await nested()
}catch(error){
  if(app&&page)console.error(await ui('['+status+'?.textContent,'+stack+'?.innerText,document.querySelector(".toast")?.textContent,window.trace]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-calls-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
