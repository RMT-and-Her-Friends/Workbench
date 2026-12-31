// Real editor and workers in an isolated profile. Only loop controllers and variables.
import {macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from '../helpers/windows.mjs'

const port=9381
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-control-'))
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
const add=(id,value)=>({id,kind:'variable',scope:'macro',name:'计数',op:'add',value})
const when=(id,left,right,step)=>({id,kind:'if',left,op:'eq',right,then:[step],else:[]})
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await click(role('macro-new'))
  await click(role('macro-add'))
  for(const kind of ['break','continue'])assert.equal(await ui(el('[data-macro-tool="'+kind+'"]')+'.disabled'),true)
  await click('[data-macro-tool="repeat_count"]')
  for(const kind of ['continue','break']){
    await click('[data-branch="body"] > .mc-list > '+role('macro-branch-add'))
    await click('[data-macro-tool="'+kind+'"]')
  }
  await click(role('macro-add'))
  await click('[data-macro-tool="return"]')
  await click(role('return-bind'))
  assert.equal(await setValue(app.main,role('return-value'),'宏.计数'),'宏.计数')
  const id=await ui(el('[data-macro-id][aria-current=true]')+'.dataset.macroId')
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await app.close()
  app=undefined
  const book=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const macro=book.items.find(item=>item.id===id)
  const [outer,done]=macro.steps
  assert.ok(outer.definition)
  assert.equal(outer.args.count,3)
  const [skip,exit]=outer.branches.body
  skip.breakpoint=exit.breakpoint=true
  assert.deepEqual([skip.kind,exit.kind,done.kind],['continue','break','return'])
  assert.deepEqual(done.value,{$var:'宏.计数'})

  // Use the saved controller definition for both loops. Each outer pass adds 1 + 1 + 10.
  const inner={...outer,id:'inner',itemAs:'轮次',branches:{body:[
    add('tick',1),when('first','轮次',1,skip),when('second','轮次',2,exit),add('badInner',100)
  ]}}
  outer.branches.body=[inner,add('credit',10),when('enough','宏.计数',24,{...done,breakpoint:true})]
  macro.steps=[outer,add('badRoot',1000)]
  await writeFile(macroFile(home,'library.json'),JSON.stringify(book))
  app=await launch({home,port})
  await click('[data-macro-id="'+id+'"]')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    runtimeEvents.addEventListener('macro.step',({detail:{nodeId,step}})=>{
      if(step.state==='success'||nodeId==='badInner'||nodeId==='badRoot')executed.push(nodeId)
    })
    runtimeEvents.addEventListener('macro.done',({detail})=>{window.completed=detail})
  })`)
  return {skip,exit,done}
}
async function run({skip,exit,done},debug){
  await ui('window.executed=[];window.completed=null;true')
  await click(role(debug?'macro-debug':'macro-run'))
  if(debug){
    for(let i=0;i<2;i++){
      for(const [from,to] of [[skip.id,'tick'],[exit.id,'credit']]){
        await wait(el('.mc-card[data-node-id="'+from+'"][data-debug-paused=true]')+'?.getClientRects().length')
        await click(role('macro-debug-step'))
        await wait(el('.mc-card[data-node-id="'+to+'"][data-debug-paused=true]')+'?.getClientRects().length')
        await click(role('macro-debug-continue'))
      }
    }
    await wait(el('.mc-card[data-node-id="'+done.id+'"][data-debug-paused=true]')+'?.getClientRects().length')
    const output=path.join(root,'dist','screenshots')
    await mkdir(output,{recursive:true})
    const {result:shot}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(output,'macro-control.png'),Buffer.from(shot.data,'base64'))
    await click(role('macro-debug-step'))
  }
  const result=await wait('window.completed')
  assert.equal(await ui(status+'.dataset.state'),'success',await ui(status+'.textContent'))
  assert.equal(result.returned,true)
  assert.equal(result.returnValue,'24')
  const ids=['tick',skip.id,exit.id,'credit','badInner','badRoot',done.id]
  const pass=['tick',skip.id,'tick',exit.id,'credit']
  assert.deepEqual((await ui('executed')).filter(id=>ids.includes(id)),[...pass,...pass,done.id])
  const last=await ui(`[...document.querySelectorAll('.mc-log [data-state=success] [data-role=macro-result]')].at(-1)?.textContent`)
  assert.equal(last,'24')
  console.log('PASS nested continue, nearest break and bound return',debug?'at breakpoint with step':'in ordinary run')
}
try{
  const steps=await prepare()
  await run(steps,false)
  await run(steps,true)
}catch(error){
  if(app)console.error(await ui('['+status+'?.textContent,document.querySelector(".toast")?.textContent,window.executed,window.completed]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-control-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
