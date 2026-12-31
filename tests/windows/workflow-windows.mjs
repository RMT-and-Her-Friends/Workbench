// Exercise the real editor and interpreter using a private profile and pure local tools.
import {macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdtemp,readFile,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue} from '../helpers/windows.mjs'

const port=9442
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-workflow-'))
const role=name=>'[data-role="'+name+'"]'
const card=tool=>'[data-action="'+tool+'"] '
const field=(tool,key)=>card(tool)+'[data-param="'+key+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
const second=card('if')+'.mc-if + .mc-if '
const pattern='^1970-01-01 08:00:00$'
const variables={单价:{$var:'价格.value'}}
let app
const ui=expr=>app.main.eval(expr)
const wait=(expr,options)=>app.main.wait(expr,options)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
}
async function add(tool,branch){
  await click(branch?'[data-branch="'+branch+'"] > .mc-list > '+role('macro-branch-add'):role('macro-add'))
  await click('[data-macro-tool="'+tool+'"]')
}
const saveAs=(tool,name)=>fill(card(tool)+role('macro-variable'),name)

async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await click(role('macro-new'))
  await add('calculate')
  await fill(field('calculate','expression'),'2+3')
  await saveAs('calculate','价格')
  await add('calculate_expression')
  await fill(field('calculate_expression','expression'),'单价*3')
  await fill(role('binding-name'),'单价')
  await fill(role('binding-path'),'价格.value')
  await click(role('binding-add'))
  assert.deepEqual(JSON.parse(await ui(el(field('calculate_expression','variables'))+'.value')),variables)
  await saveAs('calculate_expression','合计')
  await add('timestamp_to_date')
  await fill(field('timestamp_to_date','timestamp'),'0')
  await fill(field('timestamp_to_date','offset_minutes'),'480')
  await saveAs('timestamp_to_date','北京时间')
  await add('wait_duration')
  await fill(field('wait_duration','amount'),'1')
  assert.equal(await ui(el(field('wait_duration','unit'))+'.value'),'milliseconds')
  assert.equal(await ui(el('[data-param="_flow"]')),null)

  await add('if')
  await fill(role('macro-condition-left'),'北京时间.date')
  await fill(role('condition-op'),'matches')
  await fill(role('macro-condition-right'),pattern)
  await click(role('condition-add'))
  await fill(second+role('macro-condition-left'),'合计.value')
  await fill(second+role('macro-condition-right'),'15')
  assert.equal(await ui(el(role('condition-join'))+'.value'),'all')
  await add('return','then')
  await click(role('return-bind'))
  await fill(role('return-value'),'合计.value')

  const id=await ui(el('[data-macro-id][aria-current=true]')+'.dataset.macroId')
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await app.close()
  app=undefined
  const book=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const steps=book.items.find(m=>m.id===id).steps
  assert.deepEqual(steps.map(s=>s.rawName||s.kind),['calculate','calculate_expression','timestamp_to_date','wait_duration','if'])
  assert.deepEqual(steps[1].args,{expression:'单价*3',variables})
  assert.equal(steps[2].args.offset_minutes,480)
  assert.deepEqual(steps[3].args,{amount:1,unit:'milliseconds'})
  assert.deepEqual(steps[3].branches.body,[])
  const test=steps[4]
  assert.deepEqual([test.left,test.op,test.right],['北京时间.date','matches',pattern])
  assert.deepEqual(test.extra,[{left:'合计.value',op:'eq',right:15}])
  assert.deepEqual(test.then[0].value,{$var:'合计.value'})
  return id
}

async function run(){
  await ui('window.completed=null;window.waiting=false;true')
  await click(role('macro-run'))
}
async function finish(expected='success'){
  const result=await wait('window.completed',{timeout:expected==='stopped'?3000:15000})
  assert.equal(await ui(status+'.dataset.state'),expected,await ui(status+'.textContent'))
  assert.equal(result.cancelled,expected==='stopped')
  return result
}

try{
  const id=await prepare()
  app=await launch({home,port})
  await click('[data-macro-id="'+id+'"]')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.done',({detail})=>{window.completed=detail})
    runtimeEvents.addEventListener('macro.step',({detail:{step}})=>{
      if(step?.state==='running' && step.output?.includes('60000'))window.waiting=true
    })
  })`)
  await run()
  assert.equal(JSON.parse((await finish()).returnValue),15)
  console.log('PASS saved and reopened variable bindings, UTC offset, timed wait and combined predicates')

  // Only one condition now matches. Conjunction and disjunction must differ.
  await click(card('if')+role('macro-expand'))
  await fill(second+role('macro-condition-right'),'16')
  await run()
  assert.equal((await finish()).returned,false)
  await fill(role('condition-join'),'any')
  await run()
  assert.equal(JSON.parse((await finish()).returnValue),15)
  console.log('PASS switching between all and any changes the selected branch')

  await click(card('wait_duration')+role('macro-expand'))
  await fill(field('wait_duration','amount'),'60000')
  await run()
  await wait('window.waiting || window.completed')
  assert.equal(await ui('window.waiting'),true,'host entered a long wait')
  await click(role('macro-stop'))
  assert.equal((await finish('stopped')).returned,false)
  console.log('PASS stopping a long wait before downstream actions')

  await click(role('macro-new'))
  await add('variable')
  await fill(role('variable-name'),'进度')
  await add('while')
  const limit=role('while-limit')
  assert.equal(await ui(el(limit)+'.value'),'1000')
  await fill(limit,'3')
  await fill(role('macro-condition-left'),'宏.进度')
  await fill(role('condition-op'),'lt')
  await fill(role('macro-condition-right'),'3')
  await add('variable','body')
  const body='[data-branch="body"] '
  await fill(body+role('variable-name'),'进度')
  await fill(body+role('variable-op'),'add')
  await add('continue','body')
  await add('return')
  await click(role('return-bind'))
  await fill(role('return-value'),'宏.进度')
  await run()
  assert.equal(JSON.parse((await finish()).returnValue),3)
  await fill(limit,'2')
  await run()
  assert.match((await finish('error')).error,/2 次上限/)
  await click(card('while')+role('macro-breakpoint'))
  await click(role('macro-debug'))
  const paused=selector=>wait(el(selector+'[data-debug-paused=true]')+'?.getClientRects().length')
  await paused('[data-action="while"]')
  await click(role('macro-debug-step'))
  await paused(body+'[data-action="variable"]')
  await click(role('macro-debug-continue'))
  await paused('[data-action="while"]')
  await ui('window.completed=null;true')
  await click(role('macro-stop'))
  await finish('stopped')
  console.log('PASS variable while loop, exact limit, repeated breakpoints, stepping and stop')
}catch(error){
  if(app)console.error(await ui('['+status+'?.textContent,document.querySelector(".toast")?.textContent,window.completed]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-workflow-'))
    await rm(home,{recursive:true,force:true,maxRetries:5,retryDelay:200})
  }
}
