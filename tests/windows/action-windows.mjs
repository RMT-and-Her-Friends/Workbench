// Real WebView, saved library, plugin and macro workers in an isolated profile.
import {createMacroStore,macroFile,macroExchange} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from '../helpers/windows.mjs'

const port=9413
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-action-'))
const library=path.join(createMacroStore(home),'library.json')
const items=[
  {kind:'macro',parent:null,id:'add',name:'读取数量',steps:[
    {id:'set',kind:'variable',scope:'macro',op:'set',name:'结果',value:{$var:'参数.数量'}}
  ]},
  {kind:'macro',parent:null,id:'caller',name:'订单',steps:[],action:{enabled:true,inputs:[],output:'传回'}},
  {kind:'macro',parent:null,id:'former',name:'已删除的调用',steps:[
    {kind:'call',id:'old',macroId:'add',args:{数量:35}}
  ]},
  {kind:'macro',parent:null,id:'async',name:'后台计算',steps:[
    {kind:'call',id:'start',macroId:'add',mode:'async',args:{数量:{$var:'参数.值'}},saveAs:'任务'},
    {kind:'task',id:'wait',op:'wait',taskId:{$var:'任务'},timeoutMs:0,saveAs:'总量'},
    {kind:'return',id:'final',value:{$var:'总量'}}
  ],action:{enabled:false,inputs:[{name:'值',type:'number',default:23}]}},
  {kind:'macro',parent:null,id:'form',name:'检查参数',steps:[
    {kind:'return',id:'show',value:{$var:'参数'}}
  ],action:{enabled:false,inputs:[
    {name:'名称',type:'text',required:true},{name:'启用',type:'boolean',default:true},
    {name:'颜色',type:'choice',options:['红','绿']},{name:'路径',type:'file'},
    {name:'窗口',type:'window'},{name:'记录',type:'json'}
  ]}},
  {kind:'macro',parent:null,id:'math',name:'计算金额',steps:[
    {id:'subtotal',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression:'6 + 1'},saveAs:'小计'},
    {id:'calc',kind:'tool',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression:'6 * 7'},saveAs:'总计'},
    {id:'ret',kind:'return',value:{$var:'总计.value'}}
  ]}
]
const book=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
const role=name=>'[data-role="'+name+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const row=id=>'[data-macro-id="'+id+'"]'
const menu=id=>click(row(id)+' + '+role('macro-menu'))
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
}
async function shot(name){
  if(process.env.RMT_ACTION_SHOTS!=='1')return
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(result.data,'base64'))
}
async function open(){
  app=await launch({home,port})
  await click(row('add'))
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    const tasks=new Set()
    runtimeEvents.addEventListener('macro.task',({detail})=>tasks.add(detail.id))
    runtimeEvents.addEventListener('macro.done',({detail})=>{if(!tasks.delete(detail.id))window.done=detail})
  })`)
}
async function run(expected,preset){
  await ui('window.done=null;true')
  await click(role('macro-run'))
  if(preset!==undefined){
    if(preset)await fill('#macro-run-args '+role('action-preset'),preset)
    await click('#macro-run-args '+role('action-run'))
  }
  const result=await wait('window.done')
  assert.equal(result.returned,true,JSON.stringify(result))
  assert.equal(JSON.parse(result.returnValue),expected)
}
async function configure(){
  await menu('add')
  await click(role('macro-action'))
  await click(role('action-add-input'))
  await fill(role('action-name'),'数量')
  await fill(role('action-type'),'number')
  await fill(role('action-default'),'7')
  await fill(role('action-output'),'宏.结果')
  await click(role('action-add-preset'))
  await fill(role('action-preset-name'),'一打')
  await fill('#macro-action '+role('action-value'),'12')
  await shot('action')
  await click(role('action-save'))
  await wait('!document.querySelector("#macro-action")')
  await run(7,'')
  await run(12,'一打')
  await click(role('macro-debug'))
  await click('#macro-run-args '+role('action-cancel'))
  await wait('!document.querySelector("#macro-run-args")')
  await ui('window.done=null;true')
  await click(role('macro-debug'))
  await fill('#macro-run-args '+role('action-value'),'15')
  await click('#macro-run-args '+role('action-run'))
  await wait('!!document.querySelector("[data-node-id=set][data-debug-paused=true]")')
  await click(role('macro-debug-step'))
  assert.equal(JSON.parse((await wait('window.done')).returnValue),15)
  await click(role('macro-triggers'))
  await click(role('trigger-add-interval'))
  await fill(role('trigger-seconds'),'2')
  await fill('#macro-triggers '+role('action-preset'),'一打')
  await ui('window.done=null;true')
  await click(role('trigger-save'))
  await wait('!document.querySelector("#macro-triggers[open]")')
  assert.equal((await book()).find(m=>m.id==='add').triggers[0].args.数量,12)
  assert.equal(JSON.parse((await wait('window.done')).returnValue),12)
  await click(role('macro-triggers'))
  await fill(role('trigger-seconds'),'3600')
  await click(role('trigger-save'))
  await wait('!document.querySelector("#macro-triggers[open]")')
  console.log('PASS typed defaults, presets, debug stepping, cancellation and timer trigger parameters')
}
async function typed(){
  await click(row('async'))
  await run(23,'')
  await click(row('form'))
  await ui('window.done=null;true')
  await click(role('macro-run'))
  const submit='#macro-run-args '+role('action-run')
  await click(submit)
  await wait('document.querySelector("#macro-run-args .mt-error")?.textContent.includes("名称")')
  const values={名称:'订单',启用:'false',颜色:'绿',路径:library,窗口:'示例窗口',记录:'[1,null]'}
  for(const [name,value] of Object.entries(values)){
    await fill('#macro-run-args '+role('action-value')+'[data-param="'+name+'"]',value)
  }
  await click(submit)
  assert.deepEqual(JSON.parse((await wait('window.done')).returnValue),
    {...values,启用:false,窗口:{$window:'示例窗口'},记录:[1,null]})
  console.log('PASS async argument binding, required inputs and typed text, switch, choice, file, window and JSON')
}
async function reuse(){
  await click(row('caller'))
  await click(role('macro-add'))
  await click('.ms-action[data-custom-action="add"]')
  const call='[data-action="call"] '
  await fill(call+role('macro-variable'),'传回')
  await run(7)
  await menu('add')
  await click(role('macro-action'))
  await fill(role('action-default'),'9')
  await click(role('action-save'))
  await wait('!document.querySelector("#macro-action")')
  await click(row('caller'))
  await run(9)
  if(!await ui('!!'+el(call+role('action-value'))))await click(call+role('macro-expand'))
  await fill(call+role('action-value'),'42')
  await shot('action-call')
  await run(42)
  await app.close()
  app=undefined
  const parent=(await book()).find(m=>m.id==='caller')
  assert.equal(parent.steps[0].macroId,'add')
  assert.deepEqual(parent.steps[0].args,{数量:42})
  await open()
  await click(row('caller'))
  await run(42)
  console.log('PASS live reference, literal override and reload')
}
async function bundle(){
  await menu('caller')
  await click(role('macro-export'))
  await click(role('action-confirm'))
  const file=await wait(el('.ma-preview input[readonly]')+'?.value')
  assert.equal(path.dirname(file),macroExchange(home,'exports'))
  const bytes=await readFile(file,'utf8')
  const data=JSON.parse(bytes)
  assert.equal(data.items.length,2)
  assert.ok(data.items.every(m=>!m.triggers?.length))
  await click(role('action-done'))
  data.items[1].steps.push({kind:'variable',id:'shared',scope:'shared',op:'set',name:'计数',value:42})
  const shared=params=>ui(`import('./protocol.js').then(({request})=>request('macro.shared',${JSON.stringify(params)}))`)
  await shared({op:'set',name:'计数',value:1})
  await ui(`(()=>{
    const input=${el(role('macro-bundle'))}
    const transfer=new DataTransfer()
    transfer.items.add(new File([${JSON.stringify(JSON.stringify(data))}],'test.action.json',{type:'application/json'}))
    input.files=transfer.files
    input.dispatchEvent(new Event('change'))
    return true
  })()`)
  await wait('document.querySelector(".ma-preview")?.innerText.includes("计数 → 计数_导入")')
  const collision=await shared({op:'set',name:'计数_导入',value:2})
  await click(role('action-confirm'))
  await wait('document.querySelector(".ma-preview")?.innerText.includes("共享变量名称已变化")')
  assert.equal((await book()).length,items.length)
  await shared({op:'delete',name:'计数_导入',expectedVersion:collision.versions.计数_导入})
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const added=(await book()).slice(items.length)
  assert.equal(added.length,2)
  assert.equal(added[0].steps[0].macroId,added[1].id)
  assert.notEqual(added[1].id,'add')
  assert.equal(added[1].steps.at(-1).name,'计数_导入')
  await run(42)
  const {variables}=await shared({op:'list'})
  assert.equal(variables.计数,'1')
  assert.equal(variables.计数_导入,'42')
  console.log('PASS isolated shared names, commit-time conflict, fresh IDs and no triggers')
  return added
}
async function extract(){
  await click(row('math'))
  await run(42)
  await menu('math')
  await click(role('macro-extract'))
  await fill(role('action-title'),'计算总价')
  await click('input[data-step="subtotal"]')
  await click('input[data-step="calc"]')
  assert.equal(await ui('document.querySelector(".ma-selection").scrollWidth<=document.querySelector(".ma-selection").clientWidth'),true)
  await shot('action-extract')
  await click(role('action-confirm'))
  await wait('!document.querySelector("#macro-pop[open]")')
  const saved=await book()
  const call=saved.find(m=>m.id==='math').steps[0]
  assert.equal(call.saveAs,'总计')
  assert.equal(saved.find(m=>m.id===call.macroId).action.output,'总计')
  assert.equal(saved.find(m=>m.id===call.macroId).steps.length,2)
  await run(42)
  console.log('PASS extracted tool result retains its value in the caller')
}
async function maintain(imported){
  await click(row('former'))
  await click('[data-node-id="old"] button[title="删除步骤"]')
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),false)
  await menu('add')
  await click(role('macro-references'))
  await shot('action-references')
  await click('#macro-pop '+role('action-reference')+row('caller'))
  await wait(el(row('caller')+'[aria-current=true]')+'?.getClientRects().length')
  const card='[data-action="call"][data-custom-action="add"] '
  await wait(el(card+role('action-value'))+'?.value==="42"')
  await shot('action-origin')
  await click(card+role('call-open'))
  await wait(el(row('add')+'[aria-current=true]')+'?.getClientRects().length')
  await menu('add')
  await click(role('macro-action'))
  await fill(role('action-name'),'件数')
  await click(role('action-save'))
  await wait('!document.querySelector("#macro-action")')
  const saved=await book()
  const macro=id=>saved.find(m=>m.id===id)
  const add=macro('add')
  assert.equal(add.action.inputs[0].name,'件数')
  assert.deepEqual(add.steps[0].value,{$var:'参数.件数'})
  assert.deepEqual(add.action.presets[0].args,{件数:12})
  assert.deepEqual(add.triggers[0].args,{件数:12})
  assert.deepEqual(macro('caller').steps[0].args,{件数:42})
  assert.deepEqual(macro('async').steps[0].args,{件数:{$var:'参数.值'}})
  for(const copy of imported)assert.deepEqual(macro(copy.id),copy)
  await click(row('former'))
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),true)
  await click(row('caller'))
  await run(42)
  const before=await readFile(macroFile(home,'library.json'),'utf8')
  for(const change of ['remove','type']){
    await menu('add')
    await click(role('macro-action'))
    if(change==='remove')await click(role('action-remove-input'))
    else{
      await click(role('action-remove-preset'))
      await fill(role('action-type'),'boolean')
    }
    await click(role('action-save'))
    await wait(el('#macro-pop '+role('impact-confirm'))+'?.getClientRects().length')
    assert.match(await ui(el('#macro-pop')+'.innerText'),/订单/)
    if(change==='remove')await shot('action-impact')
    await click('#macro-pop '+role('impact-cancel'))
    await wait('!document.querySelector("#macro-pop[open]")')
    await click('#macro-action '+role('action-cancel'))
    await wait('!document.querySelector("#macro-action")')
    assert.equal(await readFile(macroFile(home,'library.json'),'utf8'),before)
  }
  console.log('PASS reference navigation, parameter rename, isolated copies and cancelled deletion/type change')
  // An edit made outside the workbench must leave both the original and all
  // callers untouched. Restore the same disk revision and check the editor.
  await menu('add')
  await click(role('macro-action'))
  await fill(role('action-name'),'总件数')
  await writeFile(macroFile(home,'library.json'),before+'\n')
  await click(role('action-save'))
  await wait('document.querySelector("#macro-action .mt-error")?.textContent.includes("保存失败")')
  assert.equal(await readFile(macroFile(home,'library.json'),'utf8'),before+'\n')
  await writeFile(macroFile(home,'library.json'),before)
  await click('#macro-action '+role('action-cancel'))
  await wait('!document.querySelector("#macro-action")')
  await click(row('caller'))
  await run(42)
  await menu('add')
  await click(role('macro-action'))
  assert.equal(await ui(el(role('action-name'))+'.value'),'件数')
  await click(role('action-remove-input'))
  await click(role('action-save'))
  await click('#macro-pop '+role('impact-confirm'))
  await wait('!document.querySelector("#macro-action")')
  const updated=await book()
  assert.deepEqual(updated.find(m=>m.id==='add').action.inputs,[])
  assert.deepEqual(updated.find(m=>m.id==='caller').steps[0].args,{件数:42})
  console.log('PASS rollback after a disk conflict and explicit confirmation preserves caller data')
}
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  await open()
  await configure()
  await typed()
  await reuse()
  const imported=await bundle()
  await extract()
  await maintain(imported)
}catch(error){
  if(app){
    await shot('action-error').catch(()=>{})
    console.error(await ui('[document.querySelector("dialog[open]")?.innerText,document.querySelector(".toast")?.textContent,window.done]').catch(()=>null))
  }
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-action-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
