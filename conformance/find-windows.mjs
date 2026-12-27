// Real WebView2, isolated macro library. Debug only a return statement.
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
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-find-'))
const library=path.join(home,'macros','library.json')
const items=[{kind:'macro',parent:null,id:'order',name:'订单处理',steps:[
  {kind:'group',id:'outer',title:'结算',body:[
    {kind:'group',id:'inner',title:'准备数据',body:[
      {kind:'comment',id:'label',note:'核对运费'},
      {kind:'variable',id:'amount',name:'订单金额',scope:'local',op:'set',value:42,note:'核对折扣'}
    ]}
  ]},
  {kind:'tool',id:'delay',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:1739}},
  {kind:'return',id:'end',value:42,note:'核对合计'}
]},{kind:'macro',parent:null,id:'other',name:'另一流程',steps:[
  {kind:'comment',id:'extra',note:'核对其他数据'},
  {kind:'return',id:'done',value:123,breakpoint:true}
]}]
const role=name=>'[data-role="step-find'+name+'"]'
const field=role('')
const current='.mc-card[data-find-current=true]'
const card=id=>'.mc-card[data-node-id="'+id+'"]'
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
async function click(selector){
  await wait(visible(selector)+' && !'+el(selector)+'.disabled && !'+el(selector)+'.closest("[inert]")')
  await ui(el(selector)+'.focus();'+el(selector)+'.click();true')
}
async function key(key,modifiers=0){
  for(const type of ['rawKeyDown','keyUp'])await send('Input.dispatchKeyEvent',{
    type,modifiers,key,code:key==='f'?'KeyF':key,windowsVirtualKeyCode:{f:70,Enter:13,Escape:27}[key]
  })
}
async function open(){
  await key('f',2)
  await wait(visible(field)+' && document.activeElement==='+el(field))
}
async function closed(){
  await wait('!'+visible(field)+' && !'+el(current))
}
async function match(id,count='1/1'){
  await wait(el(role('-count'))+'?.textContent.replace(/\\s/g,"")==='+JSON.stringify(count))
  if(id)await wait(visible(current+card(id)))
  assert.deepEqual(await ui('[...document.querySelectorAll("'+current+'")].map(n=>n.dataset.nodeId)'),id?[id]:[])
}
async function search(text,id,count){
  assert.equal(await setValue(app.main,field,text),text)
  await match(id,count)
}
async function shot(name){
  if(process.env.RMT_FIND_SHOTS!=='1')return
  const {data}=await send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(data,'base64'))
}
async function check(){
  await click('[data-macro-id=order]')
  await wait(visible(card('outer')))
  const before=await readFile(library,'utf8')
  const toggle=id=>card(id)+' [data-role=macro-expand]'
  if(!await ui(visible(card('inner'))))await click(toggle('outer'))
  if(await ui(visible(card('label'))))await click(toggle('inner'))
  await click(toggle('outer'))
  assert.ok(!await ui(visible(card('inner'))))
  await open()
  await send('Input.insertText',{text:'核对'})
  await match('label','1/3')
  await shot('find')
  await send('Emulation.setDeviceMetricsOverride',{width:760,height:600,deviceScaleFactor:1,mobile:false})
  await wait('innerWidth===760 && innerHeight===600')
  await match('label','1/3')
  await shot('find-small')
  assert.ok(await ui('[...document.querySelectorAll(".mc-head,.mc-canvas,html")].every(n=>n.scrollWidth<=n.clientWidth+1)'))
  for(const suffix of ['','-count','-prev','-next','-close']){
    assert.ok(await ui('(()=>{const r='+el(role(suffix))+'.getBoundingClientRect();return r.width>0 && r.left>=0 && r.right<=innerWidth && r.top>=0 && r.bottom<=innerHeight})()'),suffix)
  }
  await send('Emulation.clearDeviceMetricsOverride')
  await key('Enter',8)
  await match('end','3/3')
  await key('Enter')
  await match('label','1/3')
  await key('Enter')
  await match('amount','2/3')
  await click(role('-next'))
  await match('end','3/3')
  await click(role('-prev'))
  await match('amount','2/3')
  await open()
  assert.equal(await ui(el(field)+'.value'),'核对')
  await search('结束宏','end')
  await search('准备数据','inner')
  await search('运费','label')
  await search('折扣','amount')
  await search('1739','delay')
  await search('订单金额','amount')
  await search('其他数据',null,'0/0')
  await key('Escape')
  await closed()
  await open()
  await search('合计','end')
  await click(role('-close'))
  await closed()
  await open()
  await search('核对','label','1/3')
  await click('[data-macro-id=other]')
  await wait(visible(card('extra')))
  await closed()
  await open()
  assert.equal(await ui(el(field)+'.value'),'')
  await search('核对','extra')
  assert.equal(await readFile(library,'utf8'),before)
  console.log('PASS current macro search, nested reveal, navigation, field matches, small layout, reset and unchanged library')
  await click('[data-role=macro-debug]')
  const paused=visible(card('done')+'[data-debug-paused=true]')
  await wait(paused)
  await open()
  await search('123','done')
  await key('Escape')
  await closed()
  assert.ok(await ui(paused))
  await key('Escape')
  await wait(visible('[data-role=macro-run]'))
  await click('[data-macro-id=order] + [data-role=macro-menu]')
  await click('[data-role=macro-find]')
  await wait(visible(field)+' && document.activeElement==='+el(field))
  await search('核对','label','1/3')
  await key('Enter',2)
  await match('amount','2/3')
  assert.ok(await ui(visible('[data-role=macro-run]')))
  await search('订单金额','amount')
  await click(toggle('amount'))
  const name=card('amount')+' [data-role=variable-name]'
  await click(name)
  await setValue(app.main,name,'应收金额')
  await match(null,'0/0')
  assert.ok(await ui('document.activeElement==='+el(name)))
  await click('[data-role=macro-undo]')
  await match('amount')
  assert.equal(await ui(el(name)+'.value'),'订单金额')
  console.log('PASS search menu, edit and undo refresh, Ctrl+Enter navigation and Esc during debugging')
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
    assert.ok(path.basename(home).startsWith('rmt-find-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
