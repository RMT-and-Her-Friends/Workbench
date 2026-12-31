// Exercise only local data and variables in a fresh WebView2 profile.
import {macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdtemp,readFile,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue} from '../helpers/windows.mjs'

const port=9441
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-data-'))
const role=name=>'[data-role="'+name+'"]'
const card=tool=>'[data-action="'+tool+'"] '
const field=(tool,key)=>card(tool)+'[data-param="'+key+'"]'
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
async function fill(selector,value){
  await wait(el(selector)+'?.getClientRects().length')
  assert.equal(await setValue(app.main,selector,value),value)
}
async function add(tool,inside=false){
  await click(inside?'[data-branch="body"] > .mc-list > '+role('macro-branch-add'):role('macro-add'))
  await click('[data-macro-tool="'+tool+'"]')
}
async function bind(tool,key,name){
  await click(card(tool)+'[data-bind="'+key+'"]')
  await fill(field(tool,key),name)
}
const saveAs=(tool,name)=>fill(card(tool)+role('macro-variable'),name)
const hidden=(tool,key)=>ui(el(field(tool,key))+'.closest(".mf-field").hidden')

async function prepare(){
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app=await launch({home,port})
  await click(role('macro-new'))
  await add('text_split')
  await fill(card('text_split')+'textarea[data-param="text"]','甲\n乙\n丙')
  assert.equal(await hidden('text_split','separator'),false)
  assert.equal(await hidden('text_split','length'),true)
  await fill(field('text_split','mode'),'正则')
  assert.equal(await ui(el(field('text_split','pattern'))+'.getAttribute("aria-required")'),'true')
  await fill(field('text_split','pattern'),'[，,]')
  await fill(field('text_split','pattern'),'')
  await fill(field('text_split','mode'),'按行')
  for(const key of ['pattern','separator','length'])assert.equal(await hidden('text_split',key),true)
  await saveAs('text_split','名单')

  await add('array_edit')
  await bind('array_edit','items','名单.items')
  assert.equal(await hidden('array_edit','value'),true)
  await fill(field('array_edit','operation'),'追加')
  await fill(field('array_edit','value'),'"丁"')
  await fill(field('array_edit','operation'),'反转')
  assert.equal(await hidden('array_edit','value'),false)
  assert.equal(await ui(el(field('array_edit','value'))+'.value'),'"丁"')
  assert.match(await ui(el(field('array_edit','value'))+'.validationMessage'),/不使用/)
  await fill(field('array_edit','operation'),'追加')
  assert.equal(await ui(el(field('array_edit','value'))+'.validationMessage'),'')
  await saveAs('array_edit','新名单')
  await add('calculate')
  await fill(field('calculate','expression'),'1+1')
  await saveAs('calculate','位置')
  await add('array_get')
  await bind('array_get','items','新名单.items')
  await bind('array_get','index','位置.value')
  await saveAs('array_get','第二项')
  await add('random_integer')
  await bind('random_integer','min','位置.value')
  await fill(field('random_integer','max'),'2')
  await saveAs('random_integer','随机数')
  await add('random_wait')
  for(const key of ['min_ms','max_ms'])await fill(field('random_wait',key),'1')

  await add('text_to_number')
  await fill(field('text_to_number','text'),' -003.50 ')
  await saveAs('text_to_number','价格')
  await add('for_each')
  await bind('for_each','items','新名单.items')
  assert.equal(await ui(el(role('macro-item-as'))+'.value'),'本轮')
  assert.equal(await ui(el('[data-feedback],[data-param="_flow"]')),null)
  await saveAs('for_each','总数')
  await add('variable',true)
  await fill(role('variable-op'),'append')
  await fill(role('variable-name'),'汇总')
  await click(role('variable-bind'))
  await fill(role('variable-value'),'本轮.item')
  await add('return')
  await fill(role('return-value'),JSON.stringify(['宏.汇总','总数','第二项.value','随机数.value','名单.count','价格.value'].map($var=>({$var}))))
  const id=await ui(el('[data-macro-id][aria-current=true]')+'.dataset.macroId')
  await ui(el(role('macro-save'))+'.click();true')
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  await app.close()
  app=undefined
  const book=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
  const steps=book.items.find(m=>m.id===id).steps
  assert.deepEqual(steps[0].args,{text:'甲\n乙\n丙',mode:'按行'})
  assert.deepEqual(steps[1].args,{items:{$var:'名单.items'},operation:'追加',value:'丁'})
  assert.deepEqual(steps.at(-2).args,{items:{$var:'新名单.items'}})
  assert.deepEqual(steps.at(-2).branches.body[0].value,{$var:'本轮.item'})
  return id
}
try{
  const id=await prepare()
  app=await launch({home,port})
  await click('[data-macro-id="'+id+'"]')
  await click(card('for_each')+role('macro-expand'))
  await wait(el(field('for_each','items'))+'?.value==="新名单.items"')
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>{window.completed=detail}))")
  await click(role('macro-run'))
  const result=await wait('window.completed')
  assert.equal(await ui(status+'.dataset.state'),'success',await ui(status+'.textContent'))
  assert.deepEqual(JSON.parse(result.returnValue),['甲乙丙丁',4,'乙',2,3,-3.5])
  console.log('PASS data editor, conditional arguments, saved bindings, typed iteration and random actions')
}catch(error){
  if(app)console.error(await ui('['+status+'?.textContent,document.querySelector(".toast")?.textContent,window.completed]').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-data-'))
    await rm(home,{recursive:true,force:true,maxRetries:5,retryDelay:200})
  }
}
