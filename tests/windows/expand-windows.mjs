// Real WebView and macro workers, with only the temporary library modified.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from '../helpers/windows.mjs'

const port=9415
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-expand-'))
const library=path.join(createMacroStore(home),'library.json')
const macro=(id,name,steps)=>({kind:'macro',parent:null,id,name,steps})
const ref=name=>({$var:name})
const amount=(id,op,value)=>({id,kind:'variable',scope:'macro',name:'金额',op,value})
const result=value=>({id:'result',kind:'return',value})
const quote=(id,price)=>({id,kind:'call',macroId:'child',mode:'sync',args:{原价:price},saveAs:'小计'})
const child=macro('child','计算小计',[
  amount('base','set',ref('参数.原价')),amount('fee','add',ref('参数.运费')),
  amount('extra','add',1),result(ref('宏.金额')),{id:'unreachable',kind:'return',value:-1}
])
child.action={enabled:true,inputs:[{name:'原价',type:'number',required:true},{name:'运费',type:'number',default:2}]}
const formula=macro('formula','计算两次',['one','two'].map(id=>({
  id,kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression:ref('参数.算式')}
})))
formula.action={enabled:true,inputs:[{name:'算式',type:'text',default:'6 * 7'}]}
const guarded=macro('guarded','分支与循环',[
  amount('base','set',0),
  {kind:'flow',id:'loop',plugin:'rmt-basic',server:'basic',rawName:'repeat_count',definition:'old',args:{count:2},
    branches:{body:[{kind:'if',id:'when',left:'宏.金额',op:'eq',right:0,
      then:[amount('first','add',1)],else:[amount('second','add',2)]}]}},
  {kind:'try',id:'guard',body:[{...formula.steps[0],args:{expression:'1 / 0'}}],
    catch:[amount('caught','add',4)],finally:[amount('finally','add',8)]}
])
guarded.action={enabled:true,inputs:[],output:'宏.金额'}
const items=[
  macro('parent','订单',[amount('initial','set',40),quote('price',ref('宏.金额')),result([ref('宏.金额'),ref('小计')])]),
  child,
  formula,
  macro('plain','普通步骤',[{id:'simple',kind:'call',macroId:'formula',args:{}},result(88)]),
  guarded,
  macro('control','流程测试',[{id:'process',kind:'call',macroId:'guarded',args:{},saveAs:'结果'},result(ref('结果'))]),
  macro('middle','计算包装费',[quote('inner',10),result(ref('小计'))]),
  macro('nested','包装订单',[{id:'outer',kind:'call',macroId:'middle',args:{},saveAs:'包装费'},result(ref('包装费'))]),
  macro('async','后台计算',[
    {...quote('start',20),mode:'async',saveAs:'任务'},
    {id:'wait',kind:'task',op:'wait',taskId:ref('任务'),timeoutMs:0,saveAs:'总额'},result(ref('总额'))
  ])
]
const role=name=>'[data-role="'+name+'"]'
const card=id=>'[data-node-id="'+id+'"]'
const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const book=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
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
async function open(){
  app=await launch({home,port})
  await select('parent')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    const tasks=new Set()
    runtimeEvents.addEventListener('macro.task',({detail})=>tasks.add(detail.id))
    runtimeEvents.addEventListener('macro.done',({detail})=>{if(!tasks.delete(detail.id))window.done=detail})
    runtimeEvents.addEventListener('macro.debug',({detail})=>{
      if(detail.state==='paused')window.paused=detail.nodeId
    })
  })`)
}
async function saved(id){
  const button=el(role('macro-save'))
  await ui(button+'.click();true')
  await wait(button+'.textContent.includes("已保存")')
  return (await book()).items.find(m=>m.id===id).steps
}
async function reveal(id){
  const toggle=card(id)+' '+role('macro-expand')
  await wait(el(toggle)+'?.getClientRects().length')
  if(!await ui(el(toggle)+'.ariaExpanded==="true"'))await click(toggle)
}
async function expand(id){
  await reveal(id)
  await click(card(id)+' '+role('call-expand'))
  await wait(el(card(id)+'[data-kind="inline"]')+'?.getClientRects().length')
}
async function run(expected,stepInto){
  await ui('window.done=null;window.paused=null;true')
  await click(role(stepInto?'macro-debug':'macro-run'))
  if(stepInto){
    for(const id of ['initial','price',stepInto]){
      await wait('window.paused==='+JSON.stringify(id))
      await wait(el(card(id))+'?.dataset.debugPaused==="true"')
      await click(role(id===stepInto?'macro-debug-continue':'macro-debug-step'))
    }
  }
  const done=await wait('window.done || (document.querySelector("[data-role=macro-status]")?.dataset.state==="error" && {error:document.querySelector("[data-role=macro-status]").title})')
  assert.equal(done.returned,true,JSON.stringify(done))
  assert.deepEqual(JSON.parse(done.returnValue),expected)
}
async function sync(){
  await run([40,43])
  const original=(await saved('parent'))[1]
  await expand('price')
  await reveal('price')
  await click(card('price')+' '+role('inline-undo'))
  await wait(el(card('price')+'[data-kind="call"]')+'?.getClientRects().length')
  assert.deepEqual((await saved('parent'))[1],original)
  await expand('price')
  const copy=(await saved('parent'))[1]
  assert.equal(copy.kind,'inline')
  assert.deepEqual(copy.args,original.args)
  assert.equal(copy.saveAs,original.saveAs)
  const ids=copy.body.map(n=>n.id)
  assert.equal(new Set(ids).size,child.steps.length)
  assert.ok(ids.every(id=>id&&!child.steps.some(n=>n.id===id)))
  await reveal('price')
  if(process.env.RMT_ACTION_SHOTS==='1'){
    const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(path.join(root,'target','expanded.png'),Buffer.from(result.data,'base64'))
  }
  await run([40,43],ids[0])
  await reveal(ids[2])
  const input=card(ids[2])+' '+role('variable-value')
  assert.equal(await setValue(app.main,input,'3'),'3')
  assert.equal((await saved('parent'))[1].body[2].value,3)
  assert.equal((await book()).items.find(m=>m.id==='child').steps[2].value,1)
  await reveal('price')
  await click(card('price')+' '+role('inline-undo'))
  await wait(el('#action[open] '+role('macro-undo-expand'))+'?.getClientRects().length')
  await click('#action [data-dismiss]')
  await run([40,45])
  console.log('PASS undo, fresh IDs, step into, local edits, defaults, isolated variables and early return')
}
async function plain(){
  await select('plain')
  await run(88)
  const original=await saved('plain')
  await reveal('simple')
  await click(card('simple')+' '+role('call-expand'))
  const steps=await saved('plain')
  assert.deepEqual(steps.map(n=>n.kind),['tool','tool','return'])
  for(const step of steps.slice(0,2))assert.equal(step.args.expression,'6 * 7')
  await run(88)
  await reveal(steps[0].id)
  await click(card(steps[0].id)+' '+role('inline-undo'))
  assert.deepEqual(await saved('plain'),original)
  console.log('PASS direct steps, substituted defaults and undo of multiple tools')
}
async function nested(){
  // Accept the installed flow definition in the editor before calling it.
  await select('guarded')
  await reveal('loop')
  await click(card('loop')+' .mc-body > button:first-child')
  assert.notEqual((await saved('guarded'))[1].definition,'old')
  await select('control')
  await run(15)
  await expand('process')
  await run(15)
  console.log('PASS conditions, repeat, caught errors, finally and implicit output')
  await select('nested')
  await expand('outer')
  const inner=(await saved('nested'))[0].body[0]
  assert.equal(inner.kind,'call')
  assert.equal(inner.macroId,'child')
  assert.notEqual(inner.id,'inner')
  await run(13)
  await expand(inner.id)
  assert.equal((await saved('nested'))[0].body[0].kind,'inline')
  await run(13)
  await select('async')
  await expand('start')
  const start=(await saved('async'))[0]
  assert.equal(start.mode,'async')
  assert.equal(start.saveAs,'任务')
  await run(23)
  console.log('PASS one level at a time and asynchronous expansion with task wait')
}
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  await open()
  await sync()
  await plain()
  await nested()
  // Delete through the editor so the host also removes the corresponding
  // binding records. Expanded copies must survive removal of every source.
  for(const id of ['middle','child','guarded']){
    const row='[data-macro-id="'+id+'"]'
    await select(id)
    await click(row+' + '+role('macro-menu'))
    await click(role('macro-delete'))
    await click(role('macro-delete-ok'))
    await wait('!'+el(row))
  }
  await app.close()
  app=undefined
  const data=await book()
  for(const id of ['middle','child','guarded']){
    assert.ok(!data.items.some(m=>m.id===id))
    assert.ok(!data.bindings.uses[id])
  }
  await open()
  await run([40,45])
  await select('control')
  await run(15)
  await select('nested')
  await run(13)
  await select('async')
  await run(23)
  console.log('PASS edited, nested and asynchronous copies after reload without source macros')
}catch(error){
  if(app)console.error(await ui('[document.querySelector("dialog[open]")?.innerText,document.querySelector(".toast")?.textContent,document.querySelector("[data-role=macro-status]")?.innerText,document.querySelector(".mc-card.has-issue")?.innerText,window.paused,window.done]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-expand-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
