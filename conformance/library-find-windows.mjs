// Exercise library search in a real WebView2 with a disposable profile.
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue} from './windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-library-find-'))
const library=path.join(home,'macros','library.json')
const items=[
  {kind:'folder',id:'shop',parent:null,name:'店铺运营'},
  {kind:'folder',id:'orders',parent:'shop',name:'订单管理'},
  {kind:'macro',id:'shipping',parent:'orders',name:'每日对账',steps:[
    {kind:'group',id:'outer',title:'发货前检查',body:[
      {kind:'group',id:'inner',title:'运费明细',disabled:true,body:[
        {kind:'variable',id:'amount',name:'运费',scope:'local',op:'set',value:12,note:'核对快递费用'}
      ]}
    ]},
    {kind:'tool',id:'delay',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:1750}}
  ]},
  {kind:'folder',id:'returns',parent:'shop',name:'售后服务'},
  {kind:'macro',id:'refund',parent:'returns',name:'每日对账',
    action:{enabled:true,inputs:[],output:'共享.核销结果'},steps:[
    {kind:'comment',id:'amount',note:'核对退款金额'},
    {kind:'comment',id:'receipt',note:'核对退货凭证并归档'}
  ]},
  {kind:'folder',id:'archive',parent:'orders',name:'待归档'},
  {kind:'macro',id:'empty',parent:'orders',name:'归档草稿',steps:[]}
]
const field='[data-role=library-find]'
const hits='[data-role=library-hit]'
const hit=(owner,id)=>hits+'[data-owner-id='+owner+'][data-step-id="'+id+'"]'
const nameHit=(kind,id)=>hits+'[data-hit-kind='+kind+'][data-owner-id='+id+']:not([data-step-id])'
const card=id=>'.mc-card[data-node-id='+id+']'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const visible=s=>el(s)+'?.getClientRects().length'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function send(method,params){
  const {error,result}=await app.main.send(method,params)
  assert.equal(error,undefined,JSON.stringify(error))
  return result
}
async function click(s){
  await wait(visible(s)+' && !'+el(s)+'.disabled && !'+el(s)+'.closest("[inert]")')
  await ui(el(s)+'.focus();'+el(s)+'.click();true')
}
async function key(key,modifiers=0){
  for(const type of ['rawKeyDown','keyUp'])await send('Input.dispatchKeyEvent',{
    type,modifiers,key,code:key==='f'?'KeyF':key,windowsVirtualKeyCode:{f:70,Enter:13,Escape:27}[key]
  })
}
async function open(){
  await key('f',10)
  await wait(visible(field)+' && document.activeElement==='+el(field))
}
async function search(text,...expected){
  assert.equal(await setValue(app.main,field,text),text)
  await wait('document.querySelectorAll("'+hits+'").length==='+expected.length+' && '+expected.map(visible).join(' && '))
}
async function selected(owner,id){
  await wait(el('[data-macro-id='+owner+'][aria-current=true]')+' && '+visible(card(id)+'[data-library-current=true]'))
  assert.equal(await ui('document.querySelectorAll(".mc-card[data-library-current=true]").length'),1)
}
async function resize(width,height){
  await send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false})
  await wait('innerWidth==='+width+' && innerHeight==='+height)
}
async function shot(name){
  if(process.env.RMT_LIBRARY_FIND_SHOTS!=='1')return
  const {data}=await send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(data,'base64'))
}
async function check(){
  await resize(1360,820)
  await wait(visible('[data-role=composer]')+' && '+visible('[data-macro-id=shipping]'))
  const before=await readFile(library,'utf8')
  const shipping=hit('shipping','amount'),refund=hit('refund','amount'),receipt=hit('refund','receipt')
  await open()
  await search('1750',hit('shipping','delay'))
  await key('Escape')
  await wait('!'+visible(field))
  await click('[data-role=right-sidebar-toggle]')
  await wait(el('#workbench-side')+'.hidden')
  await open()
  await setValue(app.main,field,'没有这个步骤')
  await wait(el('[data-role=library-results]')+'.innerText.includes("没有匹配")')
  await key('Escape')
  await wait(el('#workbench-side')+'.hidden')
  await click('[data-role=right-sidebar-toggle]')

  await click('[data-folder-id=orders]')
  await wait('!'+visible('[data-macro-id=shipping]'))
  await open()
  const folder=nameHit('folder','archive'),empty=nameHit('macro','empty')
  await search('待归档',folder)
  await key('Enter')
  await wait(visible('[data-folder-id=archive][aria-current=true]')+' && '+visible(folder+'[aria-current=true]'))
  await search('归档',folder,empty,receipt)
  await click(empty)
  await wait(visible('[data-macro-id=empty][aria-current=true]'))
  await click('[data-role=library-replace-toggle]')
  await setValue(app.main,'[data-role=library-replace]','整理')
  assert.equal(await ui(el('[data-role=library-replace-one]')+'.disabled'),true)
  await click('[data-role=library-replace-all]')
  const match='#macro-pop [data-role=replace-match]'
  await wait(visible(match+'[data-owner-id=refund][data-step-id=receipt]'))
  assert.equal(await ui('document.querySelectorAll("'+match+'").length'),1)
  await click('#macro-pop [data-role=replace-cancel]')
  await click('[data-role=library-replace-toggle]')
  await search('每日对账',nameHit('macro','shipping'),nameHit('macro','refund'))
  await click(nameHit('macro','refund'))
  await wait(visible('[data-macro-id=refund][aria-current=true]'))
  assert.equal(await ui('document.querySelectorAll(".mc-card[data-library-current]").length'),0)
  await search('共享.核销结果',hit('refund','$output'))
  await click(hit('refund','$output'))
  await wait(visible('#macro-action [data-role=action-output]'))
  assert.equal(await ui(el('#macro-action [data-role=action-output]')+'.value'),'共享.核销结果')
  await click('#macro-action [data-role=action-cancel]')
  await search('局部.运费',shipping)
  await click(shipping)
  await selected('shipping','amount')
  await search('运费',shipping,hit('shipping','inner'))
  await click(shipping)
  await click('[data-role=library-replace-toggle]')
  await click('[data-role=library-replace-one]')
  await wait(visible('#macro-pop .mr-empty'))
  assert.equal(await ui(el('#macro-pop [data-role=replace-apply]')+'.disabled'),true)
  assert.equal(await ui('document.querySelectorAll("'+match+'").length'),0)
  await click('#macro-pop [data-role=replace-cancel]')
  await click('[data-role=library-find-close]')
  assert.equal(await readFile(library,'utf8'),before)
  console.log('PASS folded folder and empty macro navigation, duplicate names, scoped variable and output, step-only replacement preview')

  await click('[data-macro-id=shipping]')
  const toggle=id=>card(id)+' [data-role=macro-expand]'
  await wait(visible(card('outer')))
  if(!await ui(visible(card('inner'))))await click(toggle('outer'))
  if(await ui(visible(card('amount'))))await click(toggle('inner'))
  await click(toggle('outer'))
  await wait('!'+visible(card('inner')))
  await click('[data-folder-id=returns]')
  await wait(el('[data-folder-id=returns][aria-current=true]'))
  await open()
  await search('核对',shipping,refund,receipt)
  const labels=await ui(el('#ms-library-find')+'.innerText')
  for(const folder of ['订单管理','售后服务'])assert.match(labels,new RegExp('店铺运营.*'+folder+'.*每日对账','s'))
  assert.equal(labels.match(/每日对账/g)?.length,2)
  await click(shipping)
  await selected('shipping','amount')
  await wait(visible(card('inner'))+' && '+visible(refund))
  assert.equal(await ui(el(field)+'.value'),'核对')
  await shot('library-find')
  await click(refund)
  await selected('refund','amount')

  await open()
  await search('核对',shipping,refund,receipt)
  const first=await ui('({...'+el(hits)+'.dataset})')
  if(first.ownerId==='refund' && first.stepId==='amount'){
    await click(shipping)
    await selected('shipping','amount')
    await open()
  }
  await key('Enter')
  await selected(first.ownerId,first.stepId)
  await key('f',2)
  const local='[data-role=step-find]'
  await wait(visible(local)+' && document.activeElement==='+el(local))
  await setValue(app.main,local,'核对')
  await wait(visible('.mc-card[data-find-current=true]'))
  await key('Escape')
  await wait('!'+visible(local))

  await resize(760,600)
  // The responsive sidebar processes matchMedia's change after the resize.
  await wait(el('#workbench-side')+'.hidden')
  await open()
  await search('核对',shipping,refund,receipt)
  await shot('library-find-small')
  await click(receipt)
  await selected('refund','receipt')
  await wait('!'+visible('#workbench-side'))
  assert.equal(await readFile(library,'utf8'),before)
  console.log('PASS library search across chat, folders and macros, nested reveal, keyboard navigation, responsive sidebar and unchanged library')

  await resize(1360,820)
  await wait(visible('#workbench-side'))
  await open()
  await search('退货凭证',receipt)
  await click(receipt)
  await click(toggle('receipt'))
  const note='#macro-pop [data-role=note-text]'
  await wait(visible(note))
  await setValue(app.main,note,'核对物流状态')
  await click('#macro-pop [data-role=note-save]')
  await wait(el('[data-role=library-results]')+'.innerText.includes("没有匹配")')
  await click('[data-role=macro-undo]')
  await wait(visible(receipt))
  await click(receipt)
  await selected('refund','receipt')
  console.log('PASS live search after note edits and undo, no matches, sidebar restoration')
}
try{
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await send('Emulation.setFocusEmulationEnabled',{enabled:true})
  await check()
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-library-find-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
