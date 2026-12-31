// Real editor and workers, isolated profile, arithmetic only.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from '../helpers/windows.mjs'

const port=9382
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-variables-'))
const library=path.join(createMacroStore(home),'library.json')
const macro=(id,name,steps)=>({id,kind:'macro',name,parent:null,steps})
const variable=(id,scope,name,op,value)=>({kind:'variable',id,scope,name,op,value})
const shared=(id,op,value)=>variable(id,'shared','进度',op,value)
const local=(id,value)=>variable(id,'local','单价','set',value)
const charge=id=>variable(id,'macro','总额','add',{$var:'局部.单价'})
const items=[
  macro('edit','计算进度',[{id:'calc',kind:'tool',plugin:'rmt-basic',server:'basic',
    rawName:'calculate',args:{expression:'6 * 7'},saveAs:'计算结果'}]),
  macro('scope','循环与分支',[local('initial',2)]),
  macro('reader','等待进度',[shared('start','set',40),shared('gate','wait',42),shared('read','read')]),
  macro('writer','更新进度',[shared('increment','add',2)]),
  macro('profile','共享字段',[
    {...variable('claim','shared','目标','compareSet',{x:7}),expected:{x:6},saveAs:'更新成功'},
    {kind:'if',id:'valid',left:'更新成功',op:'eq',right:true,
      then:[variable('setX','macro','坐标','set',{$var:'共享.目标.x'})],else:[]},
    variable('useX','macro','坐标','read')
  ]),
  macro('check','检查重启',[{...shared('timeout','wait',46),timeoutMs:500}]),
  macro('numbers','数字草稿',[
    local('amount',7),
    {kind:'if',id:'match',left:'局部.单价',op:'eq',right:7,then:[],else:[]},
    {kind:'call',id:'invoke',macroId:'edit',args:{编号:7}},
    {kind:'return',id:'answer',value:7}
  ])
]
const role=name=>'[data-role="'+name+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const status=el(role('macro-status'))
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function select(id){
  const row='[data-macro-id="'+id+'"]'
  await click(row)
  await wait(el(row)+'.ariaCurrent==="true"')
}
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
}
async function add(name){
  await click(role('macro-add'))
  await click('[data-macro-tool="'+name+'"]')
}
async function save(){
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  return JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
}
async function finish(expected){
  const state=await wait('["success","error","stopped"].includes('+status+'.dataset.state) && '+status+'.dataset.state')
  assert.equal(state,expected,await ui(status+'.textContent'))
}
async function result(value){
  await finish('success')
  const last=await ui(`[...document.querySelectorAll('.mc-log [data-state=success] [data-role=macro-result]')].at(-1)?.textContent`)
  assert.equal(JSON.parse(last),value)
}
async function prepare(){
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await select('edit')
  await add('variable')
  assert.equal(await ui(el(role('variable-scope'))+'.value'),'macro')
  assert.equal(await ui(el(role('variable-op'))+'.value'),'set')
  await fill(role('variable-name'),'本次进度')
  await click(role('variable-bind'))
  await fill(role('variable-value'),'计算结果.value')
  const book=await save()
  const node=book.items.find(m=>m.id==='edit').steps[1]
  assert.equal(node.kind,'variable')
  assert.equal(node.name,'本次进度')
  assert.deepEqual(node.value,{$var:'计算结果.value'})

  // Obtain the installed controller definition from the editor before seeding its body.
  await select('scope')
  await add('repeat_count')
  await fill('[data-param="count"]','1e309')
  const invalid=(await save()).items.find(m=>m.id==='scope').steps[1]
  assert.equal(invalid.drafts.count,'1e309')
  assert.equal(invalid.args.count,3)
  await fill('[data-param="count"]','2')
  const saved=await save()
  await app.close()
  app=undefined
  const steps=saved.items.find(m=>m.id==='scope').steps
  steps[1].branches.body=[
    {kind:'if',id:'branch',left:'局部.单价',op:'eq',right:2,
      then:[charge('inside'),local('shadow',11)],else:[]},
    charge('outside'),local('iteration',9)
  ]
  steps.push(charge('root'),variable('total','macro','总额','read'))
  saved.items.find(m=>m.id==='edit').steps.push({
    ...variable('inspect','macro','本次进度','read'),breakpoint:true
  })
  await writeFile(macroFile(home,'library.json'),JSON.stringify(saved))
  app=await launch({home,port})
  await select('scope')
  await click(role('macro-run'))
  await result(10) // (2 + 2) twice, then 2 in the parent.
  console.log('PASS local shadowing resets after each branch and iteration, macro total survives')
}
async function concurrent(){
  await select('reader')
  await click(role('macro-run'))
  await wait(el('.mc-card[data-node-id="gate"]')+'.dataset.state==="running"')
  await select('writer')
  await click(role('macro-run'))
  await finish('success')
  await select('reader')
  await result(42)
  await select('edit')
  await click(role('macro-run'))
  await result(42)
  console.log('PASS shared wait and add across concurrent workers, saved variable binding')
}
async function editValue(panel,path,action,value){
  const row=role(panel)+' .ms-value:has([data-var-path="'+path+'"])'
  await click(row+' '+role(action))
  await fill(role('var-editor-value'),String(value))
  await click(role('var-editor-save'))
  await wait(el(row)+'?.textContent.includes("'+value+'")')
}
async function debug(){
  await click(role('macro-debug'))
  await wait(el('.mc-card[data-node-id="inspect"]')+'.dataset.debugPaused==="true"')
  const sharedVars=el(role('macro-shared-vars'))
  if(!await ui(sharedVars+'?.getClientRects().length'))await click(role('macro-vars-tab'))
  await wait(sharedVars+'?.innerText.includes("进度") && '+sharedVars+'.innerText.includes("42")')
  await editValue('macro-debug-vars','宏.本次进度','debug-edit',43)
  await editValue('macro-shared-vars','共享.进度','shared-edit',44)
  const output=path.join(root,'dist','screenshots')
  await mkdir(output,{recursive:true})
  const {result:shot}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(output,'macro-variables.png'),Buffer.from(shot.data,'base64'))
  await click(role('macro-debug-continue'))
  await result(43)
  await select('writer')
  await click(role('macro-run'))
  await result(46)
  console.log('PASS paused macro and shared edits visible to resumed and independent workers')
}
async function manualShared(){
  await select('profile')
  await click(role('macro-vars-tab'))
  await click(role('shared-add'))
  await fill(role('var-editor-name'),'目标')
  await fill(role('var-editor-value'),'{"x":6}')
  await click(role('var-editor-save'))
  const path=role('macro-shared-vars')+' [data-var-path="共享.目标"]'
  await wait('!!'+el(path))
  await click(role('macro-run'))
  await result(7)
  await wait(el(path)+'.closest(".ms-value").textContent.includes("7")')
  await click(role('macro-shared-vars')+' .ms-value:has([data-var-path="共享.目标"]) '+role('shared-delete'))
  await click(role('shared-delete-ok'))
  await wait('!'+el(path))
  console.log('PASS shared object creation, atomic compare-set, typed field binding and manual deletion')

  const set=value=>ui(`import('./protocol.js').then(({request})=>request('macro.shared',${JSON.stringify(value)}))`)
  const prefix='x'.repeat(5000)
  const old=await set({op:'set',name:'目标',value:prefix+'old'})
  await click(role('macro-shared-vars')+' .ms-value:has([data-var-path="共享.目标"]) '+role('shared-delete'))
  const updated=await set({op:'set',name:'目标',value:prefix+'new',expectedVersion:old.versions.目标})
  assert.equal(old.variables.目标,updated.variables.目标)
  await click(role('shared-delete-ok'))
  await wait(el('#ms-editor [role=alert]')+'?.textContent.includes("已变化")')
  assert.equal((await set({op:'list'})).versions.目标,updated.versions.目标)
  await click('#ms-editor footer button[type=button]')
  console.log('PASS stale delete rejected for identical clipped previews')
}
const unsafeInputs=[
  ['amount','variable-value','9007199254740993'],
  ['match','macro-condition-right','-9007199254740993'],
  ['invoke','call-value','{"ids":[1e309]}'],
  ['answer','return-value','[{"id":9007199254740993}]']
]
async function numbers(reopened=false){
  await select('numbers')
  for(const [id,field,text] of unsafeInputs){
    const card='.mc-card[data-node-id="'+id+'"]'
    const input=card+' '+role(field)
    if(!await ui('!!'+el(input)))await click(card+' '+role('macro-expand'))
    if(!reopened)await fill(input,text)
    assert.equal(await ui(el(input)+'.value'),text)
    assert.match(await ui(el(card+' .mc-warning')+'.textContent'),/数字超出安全范围/)
    if(reopened)await fill(input,'"9007199254740993"')
  }
  const steps=(await save()).items.find(m=>m.id==='numbers').steps
  for(const step of steps)assert.equal(!!step.drafts,!reopened)
  const [a,b,c,d]=steps
  assert.deepEqual([a.value,b.right,c.args.编号,d.value],Array(4).fill(reopened?'9007199254740993':7))
  if(reopened)console.log('PASS unsafe literals restored as drafts after restart, quoted identifiers preserved')
}
async function restart(){
  await app.close()
  app=undefined
  app=await launch({home,port})
  await select('check')
  await click(role('macro-run'))
  await finish('error')
  assert.match(await ui(status+'.textContent'),/超时/)
  await select('writer')
  await click(role('macro-run'))
  await result(2)
  console.log('PASS shared progress cleared on restart, wait timed out and add began at zero')
}
try{
  await prepare()
  await concurrent()
  await debug()
  await manualShared()
  await numbers()
  await restart()
  await numbers(true)
}catch(error){
  if(app)console.error(await ui('['+status+'?.textContent,document.querySelector(".toast")?.textContent,document.querySelector(".mc-log")?.innerText]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-variables-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
