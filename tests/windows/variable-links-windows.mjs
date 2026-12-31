// Exercise scoped variable references in a real WebView2 and disposable library.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue,until} from '../helpers/windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-links-'))
const library=path.join(createMacroStore(home),'library.json')
const variable=(id,scope,name,value)=>({kind:'variable',id,scope,name,op:'set',value})
const items=[
  {kind:'macro',id:'orders',parent:null,name:'汇总订单',steps:[
    variable('amount','local','金额',128),
    variable('fee','local','运费',12),
    variable('total','macro','总额',{$var:'局部.金额'}),
    variable('publish','shared','进度',{$var:'宏.总额'}),
    variable('label','macro','标签','局部.金额'),
    {kind:'comment',id:'note',note:'局部.金额、宏.总额、共享.进度'}
  ]},
  {kind:'macro',id:'report',parent:null,name:'生成报表',steps:[
    variable('amount','local','金额',99),
    variable('total','macro','总额',{$var:'局部.金额'}),
    {kind:'return',id:'result',value:{$var:'共享.进度'}}
  ]},
  {kind:'macro',id:'branch',parent:null,name:'分支结算',action:{enabled:true,inputs:[],output:'局部.金额'},steps:[
    variable('outer','local','金额',100),
    {id:'choice',kind:'if',left:'局部.金额',op:'gt',right:0,then:[
      variable('inner','local','金额',50),
      {kind:'return',id:'result',value:{$var:'局部.金额'}}
    ],else:[]}
  ]}
]
const role=name=>'[data-role="'+name+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const visible=s=>el(s)+'?.getClientRects().length'
const action=(name,key)=>role('variable-'+name)+'[data-path="'+key+'"]'
const hit=(owner,id)=>role('library-hit')+'[data-owner-id="'+owner+'"][data-step-id="'+id+'"]'
const pop=name=>'#macro-pop '+role('variable-'+name)
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const shared=params=>ui("import('./protocol.js').then(({request})=>request('macro.shared',"+JSON.stringify(params)+"))")
async function click(s){
  await wait(visible(s)+' && !'+el(s)+'.disabled && !'+el(s)+'.closest("[inert]")')
  await ui(el(s)+'.click();true')
}
async function shot(name){
  if(process.env.RMT_LINK_SHOTS!=='1')return
  const {result,error}=await app.main.send('Page.captureScreenshot',{format:'png'})
  assert.equal(error,undefined,JSON.stringify(error))
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(result.data,'base64'))
}
async function variables(){
  if(!await ui(visible('#ms-vars')))await click(role('macro-vars-tab'))
  await wait(visible('#ms-vars'))
}
async function links(key,...expected){
  await variables()
  await click(action('links',key))
  await wait(expected.map(visible).join(' && '))
  assert.equal(await ui('document.querySelectorAll("[data-role=library-hit]").length'),expected.length)
}
async function rename(key,name,conflict=false,origin=''){
  await variables()
  await click(origin+action('rename',key))
  const input=pop('new-name'),save=pop('rename-save')
  await wait(visible(input))
  assert.equal(await setValue(app.main,input,name),name)
  if(key==='共享.进度')await shot('links-rename')
  if(conflict){
    if(!await ui(el(save)+'.disabled'))await click(save)
    await wait(el(pop('rename-error'))+'?.textContent.trim()')
    await click(pop('rename-cancel'))
  }else await click(save)
  await wait('!'+visible(input))
}
async function verify(local,macro,common,value){
  // A shared undo can finish after the original click returns. Wait for both
  // the refreshed sidebar and autosave before inspecting disk or moving again.
  await variables()
  for(const key of ['局部.'+local,'宏.'+macro,'共享.'+common])await wait(visible(action('rename',key)))
  const book=await until('saved variable names '+[local,macro,common],async()=>{
    const {items}=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
    const [amount,,total,publish]=items.find(m=>m.id==='orders').steps
    return amount.name===local&&total.name===macro&&publish.name===common&&items
  })
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  const steps=id=>book.find(m=>m.id===id).steps
  const [amount,fee,total,publish,label,note]=steps('orders')
  assert.deepEqual([amount.name,fee.name,total.name,publish.name],[local,'运费',macro,common])
  assert.deepEqual(total.value,{$var:'局部.'+local})
  assert.deepEqual(publish.value,{$var:'宏.'+macro})
  assert.equal(label.value,'局部.金额')
  assert.equal(note.note,items[0].steps.at(-1).note)
  const [other,sum,result]=steps('report')
  assert.deepEqual([other.name,sum.name,sum.value],['金额','总额',{$var:'局部.金额'}])
  assert.deepEqual(result.value,{$var:'共享.'+common})
  assert.deepEqual((await shared({op:'list'})).variables,{[common]:JSON.stringify(value)})
}
async function check(){
  await app.main.send('Emulation.setDeviceMetricsOverride',{width:1360,height:820,deviceScaleFactor:1,mobile:false})
  await click('[data-macro-id=orders]')
  await shared({op:'set',name:'进度',value:128})
  await variables()
  await wait(visible('[data-role=macro-shared-vars] [data-var-path="共享.进度"]'))
  await shot('links')
  await links('局部.金额',hit('orders','amount'),hit('orders','total'))
  await links('共享.进度',hit('orders','publish'),hit('report','result'))
  await shot('links-refs')
  await click(hit('report','result'))
  await wait(visible('[data-macro-id=report][aria-current=true]')+' && '+visible('.mc-card[data-node-id=result][data-library-current=true]'))
  await click('[data-macro-id=orders]')
  console.log('PASS scoped hits exclude literals, notes and unrelated macros, shared hit jumps to another macro')

  await rename('局部.金额','运费',true)
  await verify('金额','总额','进度',128)
  await rename('局部.金额','实付金额')
  await verify('实付金额','总额','进度',128)
  await click(role('macro-undo'))
  await verify('金额','总额','进度',128)
  await click(role('macro-redo'))
  await verify('实付金额','总额','进度',128)
  await rename('宏.总额','订单总额')
  await verify('实付金额','订单总额','进度',128)
  console.log('PASS conflict rejected, local undo/redo and macro rename preserve other scopes')

  await rename('共享.进度','已结算')
  await verify('实付金额','订单总额','已结算',128)
  await click('[data-macro-id=report]')
  await click(role('macro-run'))
  await wait(el(role('macro-status'))+'.dataset.state==="success" && '+el(role('macro-status'))+'.textContent.includes("已返回 128")')
  // Undo from the reader, then redo from the writer.
  await variables()
  await click(role('macro-undo'))
  await wait(visible(action('rename','共享.进度')))
  await click('[data-macro-id=orders]')
  await verify('实付金额','订单总额','进度',128)
  await click(role('macro-redo'))
  await verify('实付金额','订单总额','已结算',128)
  const expectedVersion=(await shared({op:'list'})).versions['已结算']
  await shared({op:'set',name:'已结算',value:256,expectedVersion})
  const before=await ui(el('.toast')+'.textContent')
  await click(role('macro-undo'))
  await wait(visible('.toast')+' && '+el('.toast')+'.textContent!=='+JSON.stringify(before))
  await verify('实付金额','订单总额','已结算',256)
  console.log('PASS renamed shared value returned by another macro, linked undo/redo and stale value protection')
  await click('[data-macro-id=branch]')
  await variables()
  const branch='[data-origin="2.A"] '
  await click(branch+action('links','局部.金额'))
  await wait(visible(hit('branch','inner'))+' && '+visible(hit('branch','result')))
  assert.equal(await ui('document.querySelectorAll("[data-role=library-hit]").length'),2)
  await rename('局部.金额','折后金额',false,branch)
  const readBranch=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items.find(m=>m.id==='branch')
  const changed=await readBranch()
  assert.equal(changed.action.output,'局部.金额')
  assert.equal(changed.steps[1].left,'局部.金额')
  assert.equal(changed.steps[1].then[1].value.$var,'局部.折后金额')
  await click(role('macro-undo'))
  await wait(visible(branch+action('rename','局部.金额')))
  assert.deepEqual(await readBranch(),items[2])
  await rename('局部.金额','原价',false,'[data-origin="主流程"] ')
  const outer=await readBranch()
  assert.equal(outer.action.output,'局部.原价')
  assert.equal(outer.steps[1].left,'局部.原价')
  assert.equal(outer.steps[1].then[1].value.$var,'局部.金额')
  await links('局部.原价',hit('branch','outer'),hit('branch','choice'),hit('branch','$output'))
  await click(hit('branch','$output'))
  await wait(visible(role('action-output')))
  assert.equal(await ui(el(role('action-output'))+'.value'),'局部.原价')
  console.log('PASS nested locals keep distinct bindings, restoring shadows and following action output references')
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await check()
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-links-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
