// Exercise the real editor, worker and MCP services using only arithmetic and
// an isolated test plugin. No AI endpoint, real input or user profile.
import {fixtureData} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,promptMacroTools,root,setValue,sleep,until} from './windows.mjs'

const port=9384
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-flows-'))
const plugin=path.join(home,'plugins','probe')
const trace=()=>path.join(fixtureData(home,'probe'),'calls.jsonl')
const library=path.join(home,'macros','library.json')
const calls=async()=>existsSync(trace())?(await readFile(trace(),'utf8')).trim().split('\n').map(s=>JSON.parse(s)):[]
const role=name=>'[data-role="'+name+'"]'
const card=name=>'[data-action="'+name+'"]'
const branch=name=>'[data-branch="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
const scenario=card('decide')+' [data-param="scenario"]'
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
async function workspace(id){
  page=await app.main.workspace('rmt-'+id)
  await wait(el(role(id==='macro'?'home-macro-new':'composer'))+'?.disabled===false')
  if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
}
async function click(name,selector=role(name)){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(page,selector,value),value)
}
async function save(){
  const id=await ui(el('[data-macro-id][aria-current=true]')+'.dataset.macroId')
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  const {items}=JSON.parse(await readFile(library,'utf8'))
  return items.find(item=>item.id===id)
}
async function finish(expected,timeout=15000){
  const state=await page.wait('["success","error","stopped"].includes('+status+'.dataset.state) && '+status+'.dataset.state',{timeout})
  assert.equal(state,expected,await ui(status+'.textContent'))
}
async function calculations(expected){
  const values=await ui(`[...document.querySelectorAll('.mc-log [data-state=success]')]
    .filter(row=>row.querySelector('span').textContent===row.dataset.seq+'  计算')
    .map(row=>JSON.parse(row.querySelector('[data-role=macro-result]').textContent).value)`)
  assert.deepEqual(values,expected)
}
async function prepare(){
  await mkdir(plugin,{recursive:true})
  await copyFile(path.join(root,'conformance','fixtures','flows.mjs'),path.join(plugin,'flows.mjs'))
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'probe',version:'1.0.0',
    extensions:{'local.rmt.workbench':{
      flows:{
        'worker/decide':{loop:true,branches:{a:'分支一',b:'分支二'}},
        'worker/visit':{loop:true,each:true,branches:{a:'按顺序计算'}}
      }
    }}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({
    $schema:schema+'mcp.schema.json',
    mcpServers:{worker:{type:'stdio',command:'node',args:['flows.mjs']}}
  }))
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await app.main.eval(`import('./protocol.js').then(async ({request})=>{
    const {stamp}=(await request('plugins.refresh')).plugins.find(p=>p.name==='probe')
    await request('plugins.setEnabled',{name:'probe',stamp,enabled:true})
  })`)
  await promptMacroTools(app.main,'probe')
  await workspace('chat')
  await click('tool-manage')
  await wait('!!'+el('button[data-plugin="probe"]'+role('plugin-disable')))
  assert.equal(await ui(el('input[data-tool$="__decide"],input[data-tool$="__visit"],input[data-tool="repeat_count"],input[data-tool="for_each"]')),null,
    'flow controllers should not be exposed as chat tools')
  await click('tool-done')
  await workspace('macro')
}

async function addCalculation(key,expression,variable){
  if(key)await click('add to '+key,branch(key)+' > .mc-list > '+role('macro-branch-add'))
  else await click('macro-add')
  if(key==='body'){
    // A tool notification may redraw the editor between choosing a branch
    // and choosing an action. Wait for a real redraw, without timing sleeps.
    await ui(el(branch(key))+".dataset.beforeRefresh='1'")
    await app.main.eval(`import('./protocol.js').then(async ({request})=>{
      const {publishCatalog}=await import('./plugin-runtime.js')
      publishCatalog(await request('plugins.refresh'))
    })`)
    await wait(el(branch(key))+' && !'+el(branch(key))+'.dataset.beforeRefresh')
    assert.equal(await ui(el('.ms-target')+'.hidden'),false,'refresh discarded the selected flow branch')
  }
  await click('calculate','[data-macro-tool="calculate"]')
  const scope=(key?branch(key)+' ':'.mc-steps > .mc-list > .mc-group > ')+card('calculate')+' '
  if(expression.$var)await click('bind expression',scope+'[data-bind="expression"]')
  await fill(scope+'[data-param="expression"]',expression.$var||expression)
  if(variable)await fill(scope+role('macro-variable'),variable)
}
async function repeat(){
  await click('macro-new')
  await click('macro-add')
  await click('repeat','[data-macro-tool="repeat_count"]')
  const loop=card('repeat_count')
  await click('select branch',branch('body')+' > .mc-list > '+role('macro-branch-add'))
  await click('remove selected branch',loop+' button[title="删除步骤"]')
  await click('calculate','[data-macro-tool="calculate"]')
  assert.equal(await ui('!!'+el(card('calculate'))),false,'deleted branch silently selected the root list')
  await click('macro-add')
  await click('repeat','[data-macro-tool="repeat_count"]')
  assert.equal(await ui(el(loop+' strong')+'.textContent'),'次数循环')
  assert.equal(await ui(el(loop+' [data-param="count"]')+'.value'),'3')
  assert.equal(await ui(el('[data-param="_flow"]')),null)
  await addCalculation('body','23 * 17')
  const saved=await save()
  assert.equal(saved.steps.length,1)
  const [node]=saved.steps
  assert.equal(node.kind,'flow')
  assert.ok(node.definition)
  assert.deepEqual(node.args,{count:3})
  assert.equal(node.branches.body[0].rawName,'calculate')
  await app.close()
  app=undefined
  app=await launch({home,port})
  await workspace('macro')
  await click('reopen repeat','[data-macro-id="'+saved.id+'"]')
  await wait('!!'+el('[data-macro-tool="repeat_count"]')+' && !!'+el('[data-macro-tool="calculate"]'))
  await wait('!!'+el(branch('body')+' '+card('calculate')))
  await click('macro-run')
  await finish('success')
  await calculations([391,391,391])
  console.log('PASS branch removal blocked insertion, catalog refresh preserved target, reopened repeat_count ran three child calculations')
}

async function buildExternal(){
  await click('macro-new')
  await click('macro-add')
  await click('external flow','[data-macro-tool$="decide"]')
  assert.equal(await ui(el('[data-param="_flow"]')),null)
  await fill(scenario,'pair')
  await click('macro-flow-advanced')
  await fill(role('macro-item-as'),'本轮')
  await fill(card('decide')+' '+role('macro-variable'),'最终')
  await fill('[data-feedback="a"]','中间.value')
  for(const [key,label] of [['a','分支一'],['b','分支二']]){
    assert.ok(await ui(el(branch(key))+'.textContent.includes("'+label+'")'))
    await addCalculation(key,{$var:'本轮.expr'},key==='a'?'中间':'另一结果')
  }
  await addCalculation(null,{$var:'最终.expr'})
  const saved=await save()
  assert.equal(saved.steps.length,2)
  const [node]=saved.steps
  assert.equal(node.kind,'flow')
  assert.equal(node.plugin,'probe')
  assert.ok(node.definition)
  assert.deepEqual(node.args,{scenario:'pair'})
  assert.equal(node.feedback.a,'中间.value')
  assert.equal(node.itemAs,'本轮')
  assert.equal(node.saveAs,'最终')
  for(const key of ['a','b'])assert.equal(node.branches[key][0].rawName,'calculate')
}
async function approveController(mode){
  await wait(el(role('macro-once'))+'?.getClientRects().length&&!'+el(role('macro-once'))+'.closest("[inert]")')
  assert.equal(await ui('!!'+el(role('macro-allow'))),false,'strict policy cannot be remembered across loop iterations')
  const prompt=await ui(el('.mc-prompt')+'.textContent')
  assert.ok(prompt.includes('decide')&&prompt.includes(mode),prompt)
  await click('macro-once')
}
async function startExternal(mode,invocations=1){
  await fill(scenario,mode)
  await click('macro-run')
  if(!invocations)return click('macro-deny')
  for(let i=0;i<invocations;i++)await approveController(mode)
}
const initial={state:null,previous:null,result:null}
async function external(){
  await buildExternal()
  await startExternal('pair',0)
  await finish('error')
  assert.deepEqual(await calls(),[],'plugin invoked despite refusal')
  await startExternal('pair',3)
  await finish('success')
  await calculations([57,84,39])
  assert.deepEqual(await calls(),[
    {scenario:'pair',_flow:initial},
    {scenario:'pair',_flow:{state:{index:1},previous:'a',result:57}},
    {scenario:'pair',_flow:{state:{index:2},previous:'b',result:null}}
  ])
  console.log('PASS external approval, branch order, controller state, explicit feedback, item and final values')

  for(const mode of ['error','unknown']){
    await startExternal(mode)
    await finish('error')
    if(mode==='error')assert.match(await ui(status+'.textContent'),/测试插件主动终止/)
    await calculations([])
  }
  console.log('PASS controller error and undeclared branch stop the macro')

  await startExternal('wait')
  await until('wait requested',async()=>(await calls()).at(-1)?.scenario==='wait')
  await sleep(250)
  assert.equal(await ui(status+'.dataset.state'),'running')
  await click('macro-stop')
  await finish('stopped',2500)
  await calculations([])
  assert.deepEqual((await calls()).slice(3),['error','unknown','wait'].map(scenario=>({scenario,_flow:initial})))
  console.log('PASS interrupted an 8-second host wait without resuming the flow')

  // Debugging uses the same permission and feedback protocol as a normal run.
  await fill(scenario,'pair')
  const before=await calls()
  await click('macro-debug')
  await click('macro-debug-step')
  await wait('!!'+el('.mc-prompt pre'))
  assert.deepEqual(await calls(),before)
  await approveController('pair')
  const vars=el(role('macro-debug-vars'))
  for(const [key,expr] of [['a','19 * 3'],['b','12 * 7']]){
    await wait('!!'+el(branch(key)+' [data-debug-paused=true]'))
    assert.ok(await ui(vars+'.textContent.includes('+JSON.stringify(expr)+')'))
    await click('macro-debug-step')
    await approveController('pair')
  }
  await wait(status+'.dataset.state==="paused" && '+vars+'.textContent.includes("27 + 12")')
  assert.ok(!(await ui(vars+'.textContent')).includes('本轮'))
  await click('macro-debug-continue')
  await finish('success')
  await calculations([57,84,39])
  assert.deepEqual((await calls()).slice(before.length),before.slice(0,3))
  const log=await ui('document.querySelector(".mc-log").textContent')
  assert.ok(log.includes('19 * 3')&&!log.includes('_flow'),log)
  console.log('PASS external flow stepping respects approval, scopes and explicit feedback')

  const offset=(await calls()).length
  await click('macro-new')
  await click('macro-add')
  await click('external flow','[data-macro-tool$="decide"]')
  await click('macro-flow-advanced')
  await fill('[data-feedback="a"]','跳过.value')
  for(const [key,kind] of [['a','continue'],['b','break']]){
    await click('add to '+key,branch(key)+' > .mc-list > '+role('macro-branch-add'))
    await click(kind,'[data-macro-tool="'+kind+'"]')
    await addCalculation(key,'1 + 2','跳过')
  }
  await addCalculation(null,'13 * 3')
  await startExternal('pair',2)
  await finish('success')
  await calculations([39])
  assert.deepEqual((await calls()).slice(offset),[
    {scenario:'pair',_flow:initial},
    {scenario:'pair',_flow:{state:{index:1},previous:'a',result:null}}
  ])
  console.log('PASS external loop skips feedback on continue and exits without a final call on break')
}

async function externalEach(){
  const before=await calls()
  await click('macro-new')
  await click('macro-add')
  await click('external traversal','[data-macro-tool$="visit"]')
  await fill(card('visit')+' [data-param="scenario"]','expressions')
  assert.equal(await ui(el(role('macro-item-as'))+'.value'),'本轮')
  assert.equal(await ui(el('[data-feedback]')),null)
  await addCalculation('a',{$var:'本轮.item'})
  for(const decision of ['macro-deny','macro-once']){
    await click('macro-run')
    await wait('!!'+el('.mc-prompt pre'))
    assert.match(await ui(el('.mc-prompt')+'.textContent'),/visit/)
    assert.deepEqual(await calls(),before)
    await click(decision)
    await finish(decision==='macro-deny'?'error':'success')
  }
  await calculations([3,12])
  assert.deepEqual((await calls()).slice(before.length),[{scenario:'expressions',_flow:initial}])
  console.log('PASS external traversal requires approval and invokes the plugin once for two items')
}

try{
  await prepare()
  await repeat()
  await external()
  await externalEach()
}catch(error){
  if(app)console.error('Macro status:',await ui('['+status+'?.textContent,document.querySelector(".toast")?.textContent,document.querySelector(".mc-steps")?.innerText?.slice(0,350)]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-flows-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
