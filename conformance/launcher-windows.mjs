// Only fixture data in an isolated WebView. The one plugin call is denied.
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue} from './windows.mjs'

const port=9456
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-launcher-'))
const file=path.join(home,'macros','library.json')
const macro=(id,name,step,action)=>({kind:'macro',id,name,parent:null,steps:[{id:'first',...step}],action})
const answer={kind:'return',value:{$var:'参数'}}
const params={enabled:false,inputs:[{type:'text',name:'客户',required:true},{type:'number',name:'数量',required:true}],
  presets:[{name:'固定',args:{客户:'预设客户',数量:3}},{name:'补填',args:{数量:7}}]}
const items=[
  macro('order','订单',answer,params),
  macro('hold','等候',{kind:'variable',op:'wait',scope:'shared',name:'放行',value:true,timeoutMs:120000}),
  macro('ask','写文件',{kind:'tool',plugin:'rmt-files',server:'files',rawName:'write_file',args:{path:path.join(home,'unused.txt'),content:'deny'}}),
  macro('other','订单',{kind:'return',value:42}),
  macro('last','末项',{kind:'return',value:84})
]
const write=()=>writeFile(file,JSON.stringify({version:1,items}))
const role=s=>'[data-role="'+s+'"]'
const control=name=>role('launcher-'+name)
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const tile=(id,preset)=>control('run')+'[data-entry="'+id+'"]'+(preset?'[data-preset="'+preset+'"]':':not([data-preset])')
const panel=el('#macro-launcher')
const saved='JSON.parse(localStorage.getItem("sidebar.macroLauncher"))'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const state=(selector,s)=>wait(el(selector)+'?.dataset.state==="'+s+'"')
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.focus();'+target+'.click();true')
}
async function key(name,shift=false){
  await ui('document.activeElement.dispatchEvent(new KeyboardEvent("keydown",{bubbles:true,cancelable:true,key:'+JSON.stringify(name)+',ctrlKey:'+shift+',shiftKey:'+shift+'}));true')
}
async function start(){
  app=await launch({home,port})
  await wait('!!document.querySelector("[data-macro-id=order]")')
  await ui("import('./protocol.js').then(({runtimeEvents})=>runtimeEvents.addEventListener('macro.done',({detail})=>window.done=detail))")
}
async function add(id,preset){
  assert.equal(await setValue(app.main,control('macro'),id,'change'),id)
  if(preset)assert.equal(await setValue(app.main,control('preset'),preset,'change'),preset)
  await click(control('add'))
  assert.equal(await ui(el(control('add'))+'.disabled'),true)
}
const order=tile('order','固定'),partial=tile('order','补填'),hold=tile('hold'),ask=tile('ask')
const field=name=>'#macro-run-args '+role('action-value')+'[data-param="'+name+'"]'
async function result(expected){
  const event=await wait('window.done')
  assert.equal(event.returned,true,JSON.stringify(event))
  assert.deepEqual(JSON.parse(event.returnValue),expected)
  await ui('window.done=null;true')
}
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(file))
  await write()
  await start()
  await click(role('macro-launcher'))
  await add('order','固定')
  await add('order','补填')
  for(const id of ['order','hold','ask','other','last'])await add(id)
  await click('.launch-edit[data-entry=last] '+control('up'))
  await click(control('manage'))
  await click(control('list'))
  assert.equal((await ui(saved)).layout,'list')
  await click(control('buttons'))
  assert.equal(await ui(el(hold)+'.textContent'),'等候运行')
  await click(order)
  await result({客户:'预设客户',数量:3})
  await click(partial)
  await wait(el(field('数量'))+'?.value==="7"')
  await click('#macro-run-args '+role('action-run'))
  await wait('document.querySelector("#macro-run-args .mt-error")?.textContent.includes("客户")')
  await setValue(app.main,field('客户'),'临时客户')
  await click('#macro-run-args '+role('action-run'))
  await result({客户:'临时客户',数量:7})
  await click(tile('order'))
  await wait(el(field('数量'))+'?.value===""')
  await click('#macro-run-args '+role('action-cancel'))
  await wait('!document.querySelector("#macro-run-args")')
  const entries=[{id:'order',preset:'固定'},{id:'order',preset:'补填'},...['order','hold','ask','last','other'].map(id=>({id}))]
  assert.deepEqual(await ui(saved),{layout:'buttons',entries})
  console.log('PASS direct preset, partial preset, manual inputs, validation and preferences without arguments')
  await click(hold)
  await state(hold,'running')
  await click(control('pause'))
  await state(hold,'paused')
  await ui(el(hold)+'.focus();true')
  await key('Escape')
  await wait(panel+'.hidden')
  await key('L',true)
  await wait('!'+panel+'.hidden')
  await state(hold,'paused')
  await click(control('resume'))
  await state(hold,'running')
  await click(ask)
  await state(ask,'approval')
  await click(control('open'))
  await click(role('macro-deny'))
  await wait('window.done')
  await click(role('macro-launcher'))
  await state(hold,'running')
  await click(hold)
  await click(control('stop'))
  await state(hold,'stopped')
  await click(control('wheel'))
  await click(control('next'))
  await wait(el(tile('other'))+'?.getClientRects().length')
  await key('ArrowRight')
  await wait('document.activeElement==='+el(order))
  console.log('PASS independent runs, pause, minimize, resume, existing approval, stop and wheel paging')
  await app.close()
  app=undefined
  items[0].name='改名后'
  params.presets[0].args.数量=5
  params.presets.pop()
  items.pop()
  await write()
  await start()
  await click(role('macro-launcher'))
  assert.equal(await ui(el('.launch-body')+'.dataset.layout'),'wheel')
  await state(partial,'missing')
  await state(tile('last'),'missing')
  await click(partial)
  assert.equal(await ui('!!document.querySelector("#macro-run-args")'),false)
  assert.ok(await ui(el(order)+'.textContent.includes("改名后")'))
  await click(order)
  await result({客户:'预设客户',数量:5})
  await click(control('manage'))
  await click('.launch-edit[data-entry=last] '+control('remove'))
  assert.equal((await ui(saved)).entries.some(row=>row.id==='last'),false)
  console.log('PASS restart, rename, changed preset, removed macro and missing preset without fallback')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-launcher-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
