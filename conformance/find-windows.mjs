// One disposable WebView2 session for search and replacement. Each scenario owns
// its macros and search terms so it also runs independently.
import {macroFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,root,setValue,until} from './windows.mjs'

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-find-'))
const library=path.join(home,'macros','library.json')

const stepItems=[{kind:'macro',parent:null,id:'order',name:'订单处理',steps:[
  {kind:'group',id:'outer',title:'结算',body:[
    {kind:'group',id:'inner',title:'准备数据',body:[
      {kind:'comment',id:'label',note:'核对邮费'},
      {kind:'variable',id:'amount',name:'订单金额',scope:'local',op:'set',value:42,note:'核对折扣'}
    ]}
  ]},
  {kind:'tool',id:'delay',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:1739}},
  {kind:'return',id:'end',value:42,note:'核对合计'}
]},{kind:'macro',parent:null,id:'other',name:'另一流程',steps:[
  {kind:'comment',id:'extra',note:'核对其他数据'}
]}]
const libraryItems=[
  {kind:'folder',id:'shop',parent:null,name:'店铺运营'},
  {kind:'folder',id:'orders',parent:'shop',name:'订单管理'},
  {kind:'macro',id:'shipping',parent:'orders',name:'每日对账',steps:[
    {kind:'group',id:'outer',title:'发货前检查',body:[
      {kind:'group',id:'inner',title:'运费明细',disabled:true,body:[
        {kind:'variable',id:'amount',name:'运费',scope:'local',op:'set',value:12,note:'核查快递费用'}
      ]}
    ]},
    {kind:'tool',id:'delay',plugin:'rmt-basic',server:'basic',rawName:'wait',args:{milliseconds:1750}}
  ]},
  {kind:'folder',id:'returns',parent:'shop',name:'售后服务'},
  {kind:'macro',id:'refund',parent:'returns',name:'每日对账',
    action:{enabled:true,inputs:[],output:'共享.核销结果'},steps:[
    {kind:'comment',id:'amount',note:'核查退款金额'},
    {kind:'comment',id:'receipt',note:'核查退货凭证并归档'}
  ]},
  {kind:'folder',id:'archive',parent:'orders',name:'待归档'},
  {kind:'macro',id:'empty',parent:'orders',name:'归档草稿',steps:[]}
]
const replaceItems=[
  {kind:'folder',id:'billing',parent:null,name:'账务'},
  {kind:'macro',id:'invoice',parent:'billing',name:'订单复查',steps:[
    {kind:'comment',id:'check',note:'先核对订单，再核对邮费'},
    {kind:'comment',id:'paper',note:'下载电子发票'},
    {kind:'variable',id:'code',scope:'macro',op:'set',name:'发票编号',value:1024},
    {kind:'return',id:'result',value:{$var:'宏.发票编号'}}
  ]},
  {kind:'macro',id:'credit',parent:'billing',name:'退款处理',steps:[
    {kind:'comment',id:'paper',note:'检查退款发票'},
    {kind:'comment',id:'archive',note:'保留原始发票'}
  ]}
]

const card=id=>'.mc-card[data-node-id="'+id+'"]'
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const visible=s=>el(s)+'?.getClientRects().length'
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr)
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
    type,modifiers,key,code:key.length===1?'Key'+key.toUpperCase():key,windowsVirtualKeyCode:{f:70,h:72,Enter:13,Escape:27}[key]
  })
}
async function resize(width,height){
  await send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false})
  await app.main.wait('innerWidth==='+width+' && innerHeight==='+height)
  // The shell reserves space for navigation outside this frame.
  await wait(width>1040?'innerWidth>1040':'innerWidth<=1040')
}
async function shot(name){
  const flag=name.startsWith('library')?'RMT_LIBRARY_FIND_SHOTS':name.startsWith('replace')?'RMT_REPLACE_SHOTS':'RMT_FIND_SHOTS'
  if(process.env[flag]!=='1')return
  const {data}=await send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(data,'base64'))
}
async function find(scope){
  const field=role(scope+'-find')
  await key('f',scope==='step'?2:10)
  await wait(visible(field)+' && document.activeElement==='+el(field))
}
const role=name=>'[data-role="'+name+'"]'
const toggle=id=>card(id)+' [data-role=macro-expand]'
const raw=()=>readFile(macroFile(home,'library.json'),'utf8')

const libraryField='[data-role=library-find]'
const hits='[data-role=library-hit]'
const hit=(owner,id)=>hits+'[data-owner-id='+owner+'][data-step-id="'+id+'"]'
const nameHit=(kind,id)=>hits+'[data-hit-kind='+kind+'][data-owner-id='+id+']:not([data-step-id])'
async function searchLibrary(text,...expected){
  assert.equal(await setValue(page,libraryField,text),text)
  await wait('document.querySelectorAll("'+hits+'").length==='+expected.length+' && '+expected.map(visible).join(' && '))
}
async function selected(owner,id){
  await wait(el('[data-macro-id='+owner+'][aria-current=true]')+' && '+visible(card(id)+'[data-library-current=true]'))
  assert.equal(await ui('document.querySelectorAll(".mc-card[data-library-current=true]").length'),1)
}
async function checkLibrary(){
  await wait(visible('[data-macro-id=shipping]'))
  const before=await raw()
  const shipping=hit('shipping','amount'),refund=hit('refund','amount'),receipt=hit('refund','receipt')
  await find('library')
  await searchLibrary('1750',hit('shipping','delay'))
  await key('Escape')
  await wait('!'+visible(libraryField))
  await click('[data-role=right-sidebar-toggle]')
  await wait(el('#workbench-side')+'.hidden')
  await find('library')
  await setValue(page,libraryField,'没有这个步骤')
  await wait(el('[data-role=library-results]')+'.innerText.includes("没有匹配")')
  await key('Escape')
  await wait(el('#workbench-side')+'.hidden')
  await click('[data-role=right-sidebar-toggle]')

  await click('[data-folder-id=orders]')
  await wait('!'+visible('[data-macro-id=shipping]'))
  await find('library')
  const folder=nameHit('folder','archive'),empty=nameHit('macro','empty')
  await searchLibrary('待归档',folder)
  await key('Enter')
  await wait(visible('[data-folder-id=archive][aria-current=true]')+' && '+visible(folder+'[aria-current=true]'))
  await searchLibrary('归档',folder,empty,receipt)
  await click(empty)
  await wait(visible('[data-macro-id=empty][aria-current=true]'))
  await click('[data-role=library-replace-toggle]')
  await setValue(page,'[data-role=library-replace]','整理')
  assert.equal(await ui(el('[data-role=library-replace-one]')+'.disabled'),true)
  await click('[data-role=library-replace-all]')
  const match='#macro-pop [data-role=replace-match]'
  await wait(visible(match+'[data-owner-id=refund][data-step-id=receipt]'))
  assert.equal(await ui('document.querySelectorAll("'+match+'").length'),1)
  await click('#macro-pop [data-role=replace-cancel]')
  await click('[data-role=library-replace-toggle]')
  await searchLibrary('每日对账',nameHit('macro','shipping'),nameHit('macro','refund'))
  await click(nameHit('macro','refund'))
  await wait(visible('[data-macro-id=refund][aria-current=true]'))
  assert.equal(await ui('document.querySelectorAll(".mc-card[data-library-current]").length'),0)
  await searchLibrary('共享.核销结果',hit('refund','$output'))
  await click(hit('refund','$output'))
  await wait(visible('#macro-action [data-role=action-output]'))
  assert.equal(await ui(el('#macro-action [data-role=action-output]')+'.value'),'共享.核销结果')
  await click('#macro-action [data-role=action-cancel]')
  await searchLibrary('局部.运费',shipping)
  await click(shipping)
  await selected('shipping','amount')
  await searchLibrary('运费',shipping,hit('shipping','inner'))
  await click(shipping)
  await click('[data-role=library-replace-toggle]')
  await click('[data-role=library-replace-one]')
  await wait(visible('#macro-pop .mr-empty'))
  assert.equal(await ui(el('#macro-pop [data-role=replace-apply]')+'.disabled'),true)
  assert.equal(await ui('document.querySelectorAll("'+match+'").length'),0)
  await click('#macro-pop [data-role=replace-cancel]')
  await click('[data-role=library-find-close]')
  assert.equal(await raw(),before)
  console.log('PASS folded folder and empty macro navigation, duplicate names, scoped variable and output, step-only replacement preview')

  await click('[data-macro-id=shipping]')
  await wait(visible(card('outer')))
  if(!await ui(visible(card('inner'))))await click(toggle('outer'))
  if(await ui(visible(card('amount'))))await click(toggle('inner'))
  await click(toggle('outer'))
  await wait('!'+visible(card('inner')))
  await click('[data-folder-id=returns]')
  await wait(el('[data-folder-id=returns][aria-current=true]'))
  await find('library')
  await searchLibrary('核查',shipping,refund,receipt)
  const labels=await ui(el('#ms-library-find')+'.innerText')
  for(const folder of ['订单管理','售后服务'])assert.match(labels,new RegExp('店铺运营.*'+folder+'.*每日对账','s'))
  assert.equal(labels.match(/每日对账/g)?.length,2)
  await click(shipping)
  await selected('shipping','amount')
  await wait(visible(card('inner'))+' && '+visible(refund))
  assert.equal(await ui(el(libraryField)+'.value'),'核查')
  await shot('library-find')
  await click(refund)
  await selected('refund','amount')

  await find('library')
  await searchLibrary('核查',shipping,refund,receipt)
  const first=await ui('({...'+el(hits)+'.dataset})')
  if(first.ownerId==='refund' && first.stepId==='amount'){
    await click(shipping)
    await selected('shipping','amount')
    await find('library')
  }
  await key('Enter')
  await selected(first.ownerId,first.stepId)
  await find('step')
  await setValue(page,stepField,'核查')
  await wait(visible('.mc-card[data-find-current=true]'))
  await key('Escape')
  await closed()

  await resize(760,600)
  // The responsive sidebar processes matchMedia's change after the resize.
  await wait(el('#workbench-side')+'.hidden')
  await find('library')
  await searchLibrary('核查',shipping,refund,receipt)
  await shot('library-find-small')
  await click(receipt)
  await selected('refund','receipt')
  await wait('!'+visible('#workbench-side'))
  assert.equal(await raw(),before)
  console.log('PASS switch from chat, library search across folders and macros, nested reveal, keyboard navigation, responsive sidebar and unchanged library')

  await resize(1360,820)
  await wait(visible('#workbench-side'))
  await find('library')
  await searchLibrary('退货凭证',receipt)
  await click(receipt)
  await click(toggle('receipt'))
  const note='#macro-pop [data-role=note-text]'
  await wait(visible(note))
  await setValue(page,note,'核查物流状态')
  await click('#macro-pop [data-role=note-save]')
  await wait(el('[data-role=library-results]')+'.innerText.includes("没有匹配")')
  await click('[data-role=macro-undo]')
  await wait(visible(receipt))
  await click(receipt)
  await selected('refund','receipt')
  await click(role('library-find-close'))
  await wait(el(role('macro-save'))+'.textContent.includes("已保存")')
  assert.equal(JSON.parse(await raw()).items.find(item=>item.id==='refund').steps[1].note,'核查退货凭证并归档')
  console.log('PASS live search after note edits and undo, no matches, sidebar restoration')
}

const stepRole=suffix=>role('step-find'+suffix)
const stepField=stepRole('')
const current='.mc-card[data-find-current=true]'
async function closed(){
  await wait('!'+visible(stepField)+' && !'+el(current))
}
async function stepMatch(id,count='1/1'){
  await wait(el(stepRole('-count'))+'?.textContent.replace(/\\s/g,"")==='+JSON.stringify(count))
  if(id)await wait(visible(current+card(id)))
  assert.deepEqual(await ui('[...document.querySelectorAll("'+current+'")].map(n=>n.dataset.nodeId)'),id?[id]:[])
}
async function searchStep(text,id,count){
  assert.equal(await setValue(page,stepField,text),text)
  await stepMatch(id,count)
}
async function checkSteps(){
  await click('[data-macro-id=order]')
  await wait(visible(card('outer')))
  const before=await raw()
  if(!await ui(visible(card('inner'))))await click(toggle('outer'))
  if(await ui(visible(card('label'))))await click(toggle('inner'))
  await click(toggle('outer'))
  assert.ok(!await ui(visible(card('inner'))))
  await find('step')
  await send('Input.insertText',{text:'核对'})
  await stepMatch('label','1/3')
  await shot('find')
  await resize(760,600)
  await stepMatch('label','1/3')
  await shot('find-small')
  assert.ok(await ui('[...document.querySelectorAll(".mc-head,.mc-canvas,html")].every(n=>n.scrollWidth<=n.clientWidth+1)'))
  for(const suffix of ['','-count','-prev','-next','-close']){
    assert.ok(await ui('(()=>{const r='+el(stepRole(suffix))+'.getBoundingClientRect();return r.width>0 && r.left>=0 && r.right<=innerWidth && r.top>=0 && r.bottom<=innerHeight})()'),suffix)
  }
  await resize(1360,820)
  await key('Enter',8)
  await stepMatch('end','3/3')
  await key('Enter')
  await stepMatch('label','1/3')
  await key('Enter')
  await stepMatch('amount','2/3')
  await click(stepRole('-next'))
  await stepMatch('end','3/3')
  await click(stepRole('-prev'))
  await stepMatch('amount','2/3')
  await find('step')
  assert.equal(await ui(el(stepField)+'.value'),'核对')
  await searchStep('结束宏','end')
  await searchStep('准备数据','inner')
  await searchStep('邮费','label')
  await searchStep('折扣','amount')
  await searchStep('1739','delay')
  await searchStep('订单金额','amount')
  await searchStep('其他数据',null,'0/0')
  await key('Escape')
  await closed()
  await find('step')
  await searchStep('合计','end')
  await click(stepRole('-close'))
  await closed()
  await find('step')
  await searchStep('核对','label','1/3')
  await click('[data-macro-id=other]')
  await wait(visible(card('extra')))
  await closed()
  await find('step')
  assert.equal(await ui(el(stepField)+'.value'),'')
  await searchStep('核对','extra')
  assert.equal(await raw(),before)
  console.log('PASS current macro search, nested reveal, navigation, field matches, small layout, reset and unchanged library')
  // Only debug a locally authored return. No review prompt or input devices.
  await click(role('macro-new'))
  await click(role('macro-add'))
  await click('[data-macro-tool="return"]')
  await wait(visible(role('return-value')))
  await setValue(page,role('return-value'),'123')
  await click(role('macro-breakpoint'))
  const done=await ui(el('.mc-card')+'.dataset.nodeId')
  await click(role('macro-debug'))
  const paused=visible(card(done)+'[data-debug-paused=true]')
  await wait(paused)
  await find('step')
  await searchStep('123',done)
  await key('Escape')
  await closed()
  assert.ok(await ui(paused))
  await key('Escape')
  await wait(visible('[data-role=macro-run]'))
  await click('[data-macro-id=order] + [data-role=macro-menu]')
  await click('[data-role=macro-find]')
  await wait(visible(stepField)+' && document.activeElement==='+el(stepField))
  await searchStep('核对','label','1/3')
  await key('Enter',2)
  await stepMatch('amount','2/3')
  assert.ok(await ui(visible('[data-role=macro-run]')))
  await searchStep('订单金额','amount')
  await click(toggle('amount'))
  const name=card('amount')+' [data-role=variable-name]'
  await click(name)
  await setValue(page,name,'应收金额')
  await stepMatch(null,'0/0')
  assert.ok(await ui('document.activeElement==='+el(name)))
  await click('[data-role=macro-undo]')
  await stepMatch('amount')
  assert.equal(await ui(el(name)+'.value'),'订单金额')
  console.log('PASS search menu, edit and undo refresh, Ctrl+Enter navigation and Esc during debugging')
}

const pop=name=>'#macro-pop '+role('replace-'+name)
const match=(owner,step)=>pop('match')+'[data-owner-id='+owner+'][data-step-id='+step+']'
async function replace(scope,term,replacement){
  const field=role(scope+'-find'),input=role(scope+'-replace')
  await key('h',scope==='step'?2:10)
  await wait(visible(input)+' && document.activeElement==='+el(field))
  assert.equal(await setValue(page,field,term),term)
  assert.equal(await setValue(page,input,replacement),replacement)
  await wait(visible(scope==='step'?'.mc-card[data-find-current=true]':role('library-hit')+'[data-step-id=paper]'))
}
async function layout(scope){
  const panel=scope==='step'?'.mc-find':'#ms-library-find'
  for(const selector of ['html',panel,...['find','replace','replace-one','replace-all'].map(s=>role(scope+'-'+s))]){
    assert.ok(await ui(`(()=>{
      const n=${el(selector)},r=n.getBoundingClientRect(),p=${el(panel)}.getBoundingClientRect()
      if(n===document.documentElement)return n.scrollWidth<=innerWidth+1
      return r.width>0 && r.height>0 && r.left>=Math.max(0,p.left)-1 && r.right<=Math.min(innerWidth,p.right)+1
        && r.top>=0 && r.bottom<=innerHeight+1 && (n.matches('input') || n.scrollWidth<=n.clientWidth+1)
    })()`),selector)
  }
}
async function preview(action,count){
  await click(role(action))
  await wait(visible(pop('match')))
  assert.equal(await ui('document.querySelectorAll('+JSON.stringify(pop('match'))+').length'),count)
}
async function scope(value,count){
  assert.equal(await setValue(page,pop('scope'),value,'change'),value)
  assert.equal(await ui('document.querySelectorAll('+JSON.stringify(pop('match'))+').length'),count)
}
async function finish(action){
  await click(pop(action))
  await wait('!'+visible(pop('match')))
}
async function saved(check,invoice,credit){
  await until('saved macro notes '+[check,invoice,credit],async()=>{
    const {items}=JSON.parse(await raw())
    const step=(owner,id)=>items.find(m=>m.id===owner).steps.find(n=>n.id===id)
    assert.equal(step('invoice','check').note,check)
    assert.equal(step('invoice','paper').note,invoice)
    assert.equal(step('credit','paper').note,credit)
    assert.equal(step('credit','archive').note,'保留原始发票')
    assert.equal(step('invoice','code').name,'发票编号')
    assert.deepEqual(step('invoice','result').value,{$var:'宏.发票编号'})
    return true
  })
}
async function checkReplacement(){
  await replace('library','下载电子发票','')
  await preview('library-replace-all',1)
  assert.equal(await ui(el(pop('apply'))+'.disabled'),true)
  assert.match(await ui(el(pop('error'))+'.textContent'),/不能为空/)
  await finish('cancel')
  await replace('library','电子','')
  await preview('library-replace-all',1)
  assert.equal(await ui(el('.mr-after')+'.textContent'),'下载发票')
  await finish('apply')
  await saved('先核对订单，再核对邮费','下载发票','检查退款发票')
  await click(role('library-find-close'))
  await click('[data-macro-id=invoice]')
  await wait(visible('.mc-card[data-node-id=check]'))
  await click(role('macro-undo'))
  await saved('先核对订单，再核对邮费','下载电子发票','检查退款发票')
  console.log('PASS library replacement, reject empty comment, delete substring and undo after opening the macro')
  const before=await raw()
  await click('[data-node-id=check] .mc-seq')
  await replace('step','发票','收据')
  await preview('step-replace-all',1)
  await scope('selection',0)
  assert.equal(await ui(el(pop('apply'))+'.disabled'),true)
  await finish('cancel')
  assert.equal(await raw(),before)
  await replace('step','核对','核对过')
  await preview('step-replace-one',1)
  await finish('apply')
  await saved('先核对过订单，再核对邮费','下载电子发票','检查退款发票')
  await preview('step-replace-one',1)
  assert.equal(await ui(el('.mr-after')+'.textContent'),'先核对过订单，再核对过邮费')
  await finish('cancel')
  await click(role('macro-undo'))
  await saved('先核对订单，再核对邮费','下载电子发票','检查退款发票')
  const restored=await raw()
  await replace('step','核对','复核')
  await shot('replace-local')
  await resize(760,600)
  await wait(el('#workbench-side')+'.hidden')
  await layout('step')
  await preview('step-replace-all',2)
  assert.equal(await raw(),restored)
  await finish('cancel')
  assert.equal(await raw(),restored)
  await preview('step-replace-one',1)
  await finish('apply')
  const local=['先复核订单，再核对邮费','下载电子发票','检查退款发票']
  await saved(...local)
  if(await ui(visible(role('step-find-close'))))await click(role('step-find-close'))
  console.log('PASS Ctrl+H, narrow toolbar, cancel preview and replace only the first occurrence in one note')

  const baseline=await raw()
  await replace('library','发票','收据')
  await layout('library')
  await shot('replace-small')
  await preview('library-replace-one',1)
  await finish('cancel')
  assert.equal(await raw(),baseline)
  await resize(1360,820)
  await wait(visible('#workbench-side'))
  if(!await ui(visible(role('library-replace'))))await replace('library','发票','收据')
  await preview('library-replace-all',3)
  await scope('macro:credit',2)
  await scope('folder:billing',3)
  const first=match('invoice','paper'),second=match('credit','paper'),skip=match('credit','archive')
  for(const s of [first,second,skip])assert.equal(await ui(el(s)+'.checked'),true)
  await click(second)
  assert.equal(await ui(el(second)+'.checked'),false)
  assert.equal(await ui(el(first)+'.checked'),true)
  await click(second)
  await click(skip)
  assert.equal(await ui(el(second)+'.checked'),true)
  assert.equal(await ui(el(skip)+'.checked'),false)
  await shot('replace')
  assert.equal(await raw(),baseline)
  await finish('apply')
  const batch=[local[0],'下载电子收据','检查退款收据']
  await saved(...batch)
  await click('[data-macro-id=credit]')
  await wait(visible('.mc-card[data-node-id=archive]'))
  await click(role('macro-undo'))
  await saved(...local)
  await click('[data-macro-id=invoice]')
  await wait(visible('.mc-card[data-node-id=check]'))
  await click(role('macro-redo'))
  await saved(...batch)
  console.log('PASS Ctrl+Shift+H, responsive sidebar, selection across duplicate step IDs, bindings, persisted batch undo and redo')
  await replace('step','发票','收据')
  await click(role('step-replace-all'))
  await wait(visible(pop('rename')))
  assert.equal(await ui(el(pop('apply'))+'.disabled'),true)
  await click(pop('rename'))
  const name=role('variable-new-name')
  await wait(visible(name))
  assert.equal(await ui(el(name)+'.value'),'收据编号')
  await click(role('variable-rename-save'))
  await wait('!'+visible(name))
  const invoice=JSON.parse(await raw()).items.find(m=>m.id==='invoice')
  assert.equal(invoice.steps[2].name,'收据编号')
  assert.deepEqual(invoice.steps[3].value,{$var:'宏.收据编号'})
  await click(role('macro-undo'))
  await saved(...batch)
  console.log('PASS selection, macro and folder scopes, forward cursor and separate variable rename with undo')

  await click('[data-macro-id=credit] + '+role('macro-menu'))
  await click(role('macro-delete'))
  await wait(visible(role('macro-delete-ok')))
  assert.match(await ui(el('#action p')+'.textContent'),/撤销|重做/)
  await click(role('macro-delete-ok'))
  await wait('!'+el('[data-macro-id=credit]'))
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),true)
  assert.equal(await ui(el(role('macro-redo'))+'.disabled'),false)
  await click(role('macro-redo'))
  await until('removed macro and independent redo saved',async()=>{
    const {items}=JSON.parse(await raw())
    assert.ok(!items.some(m=>m.id==='credit'))
    const invoice=items.find(m=>m.id==='invoice')
    assert.equal(invoice.steps[1].note,batch[1])
    assert.equal(invoice.steps[2].name,'收据编号')
    return true
  })
  console.log('PASS deletion warns about linked history, disables stale undo and preserves independent redo')
}

const scenarios=[
  ['--library',libraryItems,checkLibrary],
  ['--step',stepItems,checkSteps],
  ['--replace',replaceItems,checkReplacement],
]
const flags=process.argv.slice(2)
const selectedCases=scenarios.filter(([flag])=>!flags.length||flags.includes(flag))
try{
  for(const flag of flags)assert.ok(scenarios.some(([name])=>name===flag),'Unknown scenario: '+flag)
  await mkdir(path.dirname(library))
  const items=selectedCases.flatMap(([,fixtures])=>fixtures)
  await writeFile(library,JSON.stringify({version:1,items}))
  app=await launch({home,port})
  await send('Emulation.setFocusEmulationEnabled',{enabled:true})
  const chat=await app.main.workspace('rmt-chat')
  await chat.wait(visible(role('composer')))
  page=await app.main.workspace('rmt-macro')
  await resize(1360,820)
  await wait(visible(role('macro-new')))
  if(await ui(el('#workbench-side')+'.hidden'))await click(role('right-sidebar-toggle'))
  await wait(visible('#workbench-side'))
  await ui(el(role('macro-new'))+'.focus();true')
  for(const [,,check] of selectedCases)await check()
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-find-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
