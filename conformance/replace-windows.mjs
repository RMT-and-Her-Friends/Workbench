// Real WebView2, disposable library. No macros are executed.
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
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-replace-'))
const library=path.join(home,'macros','library.json')
const items=[
  {kind:'folder',id:'shop',parent:null,name:'店铺运营'},
  {kind:'macro',id:'order',parent:'shop',name:'订单复查',steps:[
    {kind:'comment',id:'check',note:'先核对订单，再核对运费'},
    {kind:'comment',id:'paper',note:'下载电子发票'},
    {kind:'variable',id:'code',scope:'macro',op:'set',name:'发票编号',value:1024},
    {kind:'return',id:'result',value:{$var:'宏.发票编号'}}
  ]},
  {kind:'macro',id:'refund',parent:'shop',name:'退款处理',steps:[
    {kind:'comment',id:'paper',note:'检查退款发票'},
    {kind:'comment',id:'archive',note:'保留原始发票'}
  ]}
]
const role=name=>'[data-role="'+name+'"]'
const pop=name=>'#macro-pop '+role('replace-'+name)
const match=(owner,step)=>pop('match')+'[data-owner-id='+owner+'][data-step-id='+step+']'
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
async function resize(width,height){
  await send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false})
  await wait('innerWidth==='+width+' && innerHeight==='+height)
}
async function shot(name){
  if(process.env.RMT_REPLACE_SHOTS!=='1')return
  const {data}=await send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(data,'base64'))
}
async function open(scope,term,replacement){
  const field=role(scope+'-find'),input=role(scope+'-replace')
  for(const type of ['rawKeyDown','keyUp'])await send('Input.dispatchKeyEvent',{
    type,modifiers:scope==='step'?2:10,key:'h',code:'KeyH',windowsVirtualKeyCode:72
  })
  await wait(visible(input)+' && document.activeElement==='+el(field))
  assert.equal(await setValue(app.main,field,term),term)
  assert.equal(await setValue(app.main,input,replacement),replacement)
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
  assert.equal(await setValue(app.main,pop('scope'),value,'change'),value)
  assert.equal(await ui('document.querySelectorAll('+JSON.stringify(pop('match'))+').length'),count)
}
async function finish(action){
  await click(pop(action))
  await wait('!'+visible(pop('match')))
}
const raw=()=>readFile(library,'utf8')
async function saved(check,order,refund){
  await until('saved macro notes '+[check,order,refund],async()=>{
    const {items}=JSON.parse(await raw())
    const step=(owner,id)=>items.find(m=>m.id===owner).steps.find(n=>n.id===id)
    assert.equal(step('order','check').note,check)
    assert.equal(step('order','paper').note,order)
    assert.equal(step('refund','paper').note,refund)
    assert.equal(step('refund','archive').note,'保留原始发票')
    assert.equal(step('order','code').name,'发票编号')
    assert.deepEqual(step('order','result').value,{$var:'宏.发票编号'})
    return true
  })
}
async function check(){
  await resize(1360,820)
  await open('library','下载电子发票','')
  await preview('library-replace-all',1)
  assert.equal(await ui(el(pop('apply'))+'.disabled'),true)
  assert.match(await ui(el(pop('error'))+'.textContent'),/不能为空/)
  await finish('cancel')
  await open('library','电子','')
  await preview('library-replace-all',1)
  assert.equal(await ui(el('.mr-after')+'.textContent'),'下载发票')
  await finish('apply')
  await saved('先核对订单，再核对运费','下载发票','检查退款发票')
  await click(role('library-find-close'))
  await click('[data-macro-id=order]')
  await wait(visible('.mc-card[data-node-id=check]'))
  await click(role('macro-undo'))
  await saved('先核对订单，再核对运费','下载电子发票','检查退款发票')
  console.log('PASS starting from chat, reject empty comment, delete substring and undo after opening the macro')
  const before=await raw()
  await click('[data-node-id=check] .mc-seq')
  await open('step','发票','收据')
  await preview('step-replace-all',1)
  await scope('selection',0)
  assert.equal(await ui(el(pop('apply'))+'.disabled'),true)
  await finish('cancel')
  assert.equal(await raw(),before)
  await open('step','核对','核对过')
  await preview('step-replace-one',1)
  await finish('apply')
  await saved('先核对过订单，再核对运费','下载电子发票','检查退款发票')
  await preview('step-replace-one',1)
  assert.equal(await ui(el('.mr-after')+'.textContent'),'先核对过订单，再核对过运费')
  await finish('cancel')
  await click(role('macro-undo'))
  await saved('先核对订单，再核对运费','下载电子发票','检查退款发票')
  const restored=await raw()
  await open('step','核对','复核')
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
  const local=['先复核订单，再核对运费','下载电子发票','检查退款发票']
  await saved(...local)
  if(await ui(visible(role('step-find-close'))))await click(role('step-find-close'))
  console.log('PASS Ctrl+H, narrow toolbar, cancel preview and replace only the first occurrence in one note')

  const baseline=await raw()
  await open('library','发票','收据')
  await layout('library')
  await shot('replace-small')
  await preview('library-replace-one',1)
  await finish('cancel')
  assert.equal(await raw(),baseline)
  await resize(1360,820)
  await wait(visible('#workbench-side'))
  if(!await ui(visible(role('library-replace'))))await open('library','发票','收据')
  await preview('library-replace-all',3)
  await scope('macro:refund',2)
  await scope('folder:shop',3)
  const first=match('order','paper'),second=match('refund','paper'),skip=match('refund','archive')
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
  await click('[data-macro-id=refund]')
  await wait(visible('.mc-card[data-node-id=archive]'))
  await click(role('macro-undo'))
  await saved(...local)
  await click('[data-macro-id=order]')
  await wait(visible('.mc-card[data-node-id=check]'))
  await click(role('macro-redo'))
  await saved(...batch)
  console.log('PASS Ctrl+Shift+H, responsive sidebar, selection across duplicate step IDs, bindings, persisted batch undo and redo')
  await open('step','发票','收据')
  await click(role('step-replace-all'))
  await wait(visible(pop('rename')))
  assert.equal(await ui(el(pop('apply'))+'.disabled'),true)
  await click(pop('rename'))
  const name=role('variable-new-name')
  await wait(visible(name))
  assert.equal(await ui(el(name)+'.value'),'收据编号')
  await click(role('variable-rename-save'))
  await wait('!'+visible(name))
  const order=JSON.parse(await raw()).items.find(m=>m.id==='order')
  assert.equal(order.steps[2].name,'收据编号')
  assert.deepEqual(order.steps[3].value,{$var:'宏.收据编号'})
  await click(role('macro-undo'))
  await saved(...batch)
  console.log('PASS selection, macro and folder scopes, forward cursor and separate variable rename with undo')

  await click('[data-macro-id=refund] + '+role('macro-menu'))
  await click(role('macro-delete'))
  await wait(visible(role('macro-delete-ok')))
  assert.match(await ui(el('#action p')+'.textContent'),/撤销|重做/)
  await click(role('macro-delete-ok'))
  await wait('!'+el('[data-macro-id=refund]'))
  assert.equal(await ui(el(role('macro-undo'))+'.disabled'),true)
  assert.equal(await ui(el(role('macro-redo'))+'.disabled'),false)
  await click(role('macro-redo'))
  await until('removed macro and independent redo saved',async()=>{
    const {items}=JSON.parse(await raw())
    assert.ok(!items.some(m=>m.id==='refund'))
    const order=items.find(m=>m.id==='order')
    assert.equal(order.steps[1].note,batch[1])
    assert.equal(order.steps[2].name,'收据编号')
    return true
  })
  console.log('PASS deletion warns about linked history, disables stale undo and preserves independent redo')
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
    assert.ok(path.basename(home).startsWith('rmt-replace-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
