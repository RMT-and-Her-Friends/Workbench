// Only a loopback model sees synthetic macro data. No chat or AI service is installed.
import assert from 'node:assert/strict'
import {copyFile,cp,mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import {randomUUID} from 'node:crypto'
import os from 'node:os'
import path from 'node:path'
import {launch,setValue,until,trustFixtureMacro,getTargets} from './windows.mjs'
import {macroFile} from './plugin-data.mjs'
import {modelManagement} from './model-management.mjs'
import {createServer} from 'node:http'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_TEST_DISTRIBUTION,'1')
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-assist-')),home=path.join(base,'home'),appDir=path.join(base,'app')
const original=path.dirname(process.env.RMT_WORKBENCH_EXE)
const executable=path.join(appDir,'rmt-workbench.exe')
const port=9457
const packages=['rmt-workbench-ui.zip','rmt-macro.zip','rmt-macro-service','rmt-basic','rmt-desktop','rmt-uia','rmt-model-settings.zip','rmt-model-service','rmt-macro-adapter'].sort()
const macro=(id,steps)=>({kind:'macro',name:id,id,parent:null,steps})
const item=macro('demo',[
  {kind:'variable',id:'first',scope:'macro',op:'set',name:'数量',value:'private-value'},
  {kind:'comment',id:'hidden',note:'private-note'}
])
const failure=macro('failed',[{kind:'return',id:'bad',value:{$var:'宏.不存在'}}])
const broken=macro('broken',[{id:'locate',kind:'target',scope:'window',windowTitle:'missing-'+randomUUID(),
  locators:[{type:'control',args:{name:'missing-'+randomUUID()}}]}])
const key='demo-'+randomUUID(),other='demo-'+randomUUID()
const requests=[],accounts=[]
let app,page,answer,cancelled=false
const model=createServer(async(req,res)=>{
  const chunks=[]
  for await(const chunk of req)chunks.push(chunk)
  requests.push(JSON.parse(Buffer.concat(chunks)))
  accounts.push(req.headers.authorization==='Bearer '+key?'first':req.headers.authorization==='Bearer '+other?'second':'wrong')
  res.writeHead(200,{'Content-Type':'application/json'})
  if(!answer){
    res.on('close',()=>{cancelled=true})
    res.flushHeaders()
    return
  }
  res.end(JSON.stringify({choices:[{message:{role:'assistant',content:JSON.stringify(answer)},finish_reason:'stop'}]}))
})
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr,{timeout:16000})
const role=name=>'[data-role="'+name+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
async function click(name){
  const el=q(name.startsWith('[')?name:role(name))
  await wait(el+'?.getClientRects().length&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
  await ui(el+'.click();true')
}
const rpc=(method,data)=>"import('./protocol.js').then(({request})=>request("+JSON.stringify(method)+','+JSON.stringify(data)+'))'
const call=(op,data)=>ui(rpc('macro.'+op,data))
const rejected=async(op,data)=>assert.ok(await ui(rpc('macro.'+op,data)+'.then(()=>false,()=>true)'),op+' should reject')
const focus=async()=>{
  await app.main.wait('!!document.querySelector("button[data-workspace=rmt-macro]")',{timeout:12000})
  page=await app.main.workspace('rmt-macro')
  await wait(q(role('home-macro-new'))+'?.disabled===false')
}
const el=name=>q(role(name))
async function send(text,reply){
  answer=reply
  await setValue(page,role('assist-text'),text)
  await click('assist-send')
}
const mode=value=>setValue(page,role('assist-mode'),value,'change')
const saved=async check=>until('macro saved',async()=>{
  const steps=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items[0].steps
  if(check(steps))return steps
})
const status=text=>wait(el('assist-status')+'?.textContent.includes('+JSON.stringify(text)+')')
const context=()=>JSON.parse(requests.at(-1).messages[1].content)

try{
  await mkdir(path.join(appDir,'plugins'),{recursive:true})
  for(const f of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(original,f),path.join(appDir,f))
  for(const f of packages)await cp(path.join(original,'plugins',f),path.join(appDir,'plugins',f),{recursive:true})
  assert.deepEqual((await readdir(path.join(appDir,'plugins'))).sort(),packages)
  await mkdir(path.join(home,'macros'),{recursive:true})
  await writeFile(path.join(home,'macros','library.json'),JSON.stringify({version:1,items:[item,failure,broken]}))
  assert.equal((await getTargets(port)).length,0)
  await new Promise(resolve=>model.listen(0,'127.0.0.1',resolve))
  const endpoint='http://127.0.0.1:'+model.address().port+'/v1'
  app=await launch({home,port,executable})
  await focus()
  const options=async purpose=>(await call('externalAdvisors',{purpose,id:randomUUID()})).plugins
  assert.deepEqual(await options('edit'),[])
  const mgmt=modelManagement(app)
  const manage=()=>mgmt.ui("document.querySelector('.workspace-tabs button')?.click();true")
  await manage()
  await mgmt.bind('rmt-model-settings')
  await mgmt.open()
  await mgmt.save({base:endpoint,key,images:true})
  await mgmt.close()
  await mgmt.bind('rmt-macro-adapter','rmt-model-service','macroAssistant')
  await mgmt.bind('rmt-macro-service','rmt-macro-adapter','macro')
  await focus()
  const [chosen]=await options('edit')
  assert.equal(chosen.plugin,'rmt-macro-adapter')
  assert.ok(chosen.destination.includes(endpoint))
  assert.equal(chosen.images,false)
  assert.equal(requests.length,0)
  console.log('PASS independent model and macro adapter bindings, no inference during initial setup or discovery')
  const offer=async()=>(await options('organize'))[0]
  const recording={events:[{index:1,action:'move',source:'screen',gapMs:0},{index:2,action:'move',source:'screen',gapMs:1}],
    candidates:[{id:'move-1-2',kind:'move',start:1,end:2,title:'精简移动'}]}
  const organize=provider=>({id:randomUUID(),purpose:'organize',provider,context:recording})
  const first=(await offer()).id
  const sendTicket=async data=>({ticket:(await call('prepareSuggestion',data)).review.ticket})
  const denied=await sendTicket(organize(first))
  assert.equal(requests.length,0)
  app.denyNextReview('prepared')
  await rejected('sendSuggestion',denied)
  await rejected('sendSuggestion',denied)
  assert.equal(app.reviews.filter(r=>r.kind==='prepared').length,1)
  const stopped=organize(first)
  const token=await sendTicket(stopped)
  await call('cancelSuggestion',{id:stopped.id})
  await rejected('sendSuggestion',token)
  const invalid=organize(first)
  await rejected('prepareSuggestion',{...invalid,context:{...recording,working:'hidden'}})
  assert.equal(requests.length,0)
  console.log('PASS scope restricted before preparation, no content leaves on refusal, cancellation, malformed input or replay')
  await ui('window.scriptErrors=[];window.addEventListener("error",e=>scriptErrors.push(e.message));true')
  await wait('!!document.querySelector("[data-macro-id=demo]")')
  await ui('document.querySelector("[data-macro-id=demo]").click();true')
  await click('macro-assist')
  await mode('inspect')
  await wait('document.querySelector(".mx-links")?.textContent.includes("宏.数量")')
  assert.equal(requests.length,0)
  await click('assist-close')
  await click('macro-assist')
  await send('等一小会',{summary:'在末尾等待',steps:[{action:'rmt-basic/basic/wait',args:{milliseconds:24}}]})
  await status('在末尾等待')
  assert.equal(requests[0].tools,undefined)
  assert.equal(context().mode,'draft')
  assert.doesNotMatch(JSON.stringify(requests[0]),/private-value|private-note/)
  assert.equal((await saved(s=>s.length===2)).length,2)
  await click('assist-apply')
  await wait('!document.querySelector("#macro-pop[open]")')
  const steps=await saved(s=>s.length===3)
  assert.equal(steps[2].args.milliseconds,24)
  assert.ok(steps[2].definition)
  await click('macro-undo')
  await saved(s=>s.length===2)
  await click('macro-redo')
  await saved(s=>s.length===3)
  console.log('PASS offline links, preview, trusted action definition, append, save, undo and redo')
  await ui('document.querySelector("[data-node-id=first] [data-role=macro-expand]").dispatchEvent(new MouseEvent("click",{bubbles:true,ctrlKey:true}));true')
  await click('macro-assist')
  assert.equal(await ui(el('assist-mode')+'.value'),'edit')
  await send('改成三',{summary:'无效建议',changes:[{index:2,value:4}]})
  await wait(el('assist-status')+'?.textContent.match(/未收到|未应用|不可修改|已发送|已生成/)!=null')
  assert.equal(await ui(el('assist-apply')+'.hidden'),true)
  assert.equal(context().steps.length,1)
  assert.doesNotMatch(JSON.stringify(requests.at(-1)),/private-value|private-note/)
  await click('assist-details')
  await send('改成三',{summary:'将值改成三',changes:[{index:1,value:3}]})
  await status('将值改成三')
  assert.equal(context().steps[0].value,'private-value')
  assert.doesNotMatch(JSON.stringify(requests.at(-1)),/private-note/)
  assert.match(await ui('document.querySelector(".mx-minus").textContent'),/private-value/)
  await click('assist-apply')
  await saved(s=>s[0].value===3)
  await click('macro-undo')
  assert.deepEqual(await saved(s=>s[0].value==='private-value'),steps)
  await click('macro-assist')
  await mode('draft')
  await send('取消测试',null)
  await until('pending model request',()=>requests.length===4)
  await click('assist-cancel')
  await until('model cancelled',()=>cancelled)
  await click('assist-close')
  console.log('PASS selected edits, invalid index rejected, private values opt-in, diffs and cancellation')
  await ui('document.querySelector("[data-macro-id=failed]").click();true')
  await trustFixtureMacro(ui,'failed')
  await click('macro-run')
  await wait(el('macro-status')+'.dataset.state==="error"||!!document.querySelector("[data-role=repair-fail]")')
  if(await ui('!!document.querySelector("[data-role=repair-fail]")'))await click('repair-fail')
  await wait(el('macro-status')+'.dataset.state==="error"')
  await click('macro-assist')
  assert.equal(await ui(el('assist-mode')+'.value'),'diagnose')
  await send('分析',{summary:'检查变量读取'})
  await status('检查变量读取')
  assert.ok(context().failure.length>0)
  assert.equal(await ui(el('assist-apply')+'.hidden'),true)
  await click('assist-close')
  console.log('PASS analysis-only diagnosis uses just the selected macro failure')
  assert.ok(accounts.every(a=>a==='first'))
  const before=requests.length
  const request=organize(first)
  const delivery=await sendTicket(request)
  answer={summary:'精简移动',suggestions:[{id:'move-1-2',reason:'相邻移动'}]}
  const suggestion=await call('sendSuggestion',delivery)
  assert.ok(suggestion.ticket)
  const adoption={id:request.id,ticket:suggestion.ticket,selection:['move-1-2']}
  await rejected('sendSuggestion',delivery)
  assert.deepEqual(context(),recording)
  const stale=await sendTicket(organize(first))
  await manage()
  await mgmt.open()
  await mgmt.save({edit:true,key:other,base:endpoint,images:true})
  await mgmt.close()
  await focus()
  await rejected('sendSuggestion',stale)
  await rejected('adoptSuggestion',adoption)
  await rejected('prepareSuggestion',organize(first))
  assert.equal(requests.length,before+1)
  const current=await offer()
  assert.notEqual(current.id,first)
  const fresh=organize(current.id)
  const actual=await call('sendSuggestion',await sendTicket(fresh))
  assert.deepEqual(await call('adoptSuggestion',{id:fresh.id,ticket:actual.ticket,selection:['move-1-2']}),
    {recording:[{id:'move-1-2',start:1,end:2}]})
  assert.equal(requests.length,before+2)
  assert.equal(accounts.at(-1),'second')
  console.log('PASS account change at same endpoint refuses a prepared request and previous adoption, fresh confirmation succeeds')
  const pixel='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
  await rejected('prepareSuggestion',{...organize(current.id),frames:[{index:3,image:pixel}]})
  const withFrame={...organize(current.id),frames:[{index:2,image:pixel}]}
  const picture=await sendTicket(withFrame)
  assert.equal(requests.length,before+2)
  await call('sendSuggestion',picture)
  const parts=requests.at(-1).messages[1].content
  assert.deepEqual(parts.map(p=>p.type),['text','image_url'])
  assert.match(parts[0].text,/图片 1 对应事件 2/)
  assert.match(parts[1].image_url.url,/^data:image\/png;base64,/)
  assert.match(app.reviews.filter(r=>r.kind==='prepared').at(-1).text,/截图　1 张/)
  await call('cancelSuggestion',{id:withFrame.id})
  console.log('PASS only an explicitly selected recording frame reaches the confirmed recipient')
  await click('[data-macro-id=broken]')
  await trustFixtureMacro(ui,'broken')
  await click('macro-run')
  await click('repair-assist')
  answer={summary:'重新定位',suggestions:[{text:'候选文字',reason:'核对可见内容'}]}
  await click('repair-send')
  await click('repair-accept')
  await wait(el('repair-apply')+'?.getClientRects().length')
  assert.doesNotMatch(JSON.stringify(requests.at(-1)),/failureTicket|macroDefinition|data:image|selectors|private-note/)
  await click('repair-fail')
  await wait('!'+el('macro-repair'))
  const items=JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
  assert.deepEqual(items[2].steps[0].locators,broken.steps[0].locators)
  const receipts=JSON.stringify(app.reviews.filter(r=>r.kind==='prepared'))
  for(const secret of [key,other,'private-value','private-note',denied.ticket])assert.ok(!receipts.includes(secret))
  assert.ok(requests.every(body=>body.tools===undefined&&body.messages.length===2))
  console.log('PASS selected repair context, no screenshot by default, retry or edit requires separate action')
}catch(error){
  if(app)console.error('approvals',app.reviews.map(r=>r.kind),app.reviews.filter(r=>['binding','prepared'].includes(r.kind)).at(-1)?.text,
    'workspace',await ui('document.body.innerText.slice(-420)').catch(()=>'<closed>'),
    'host',await app.main.eval('document.body.innerText.slice(-420)').catch(()=>'<closed>'),'request count',requests.length)
  throw error
}finally{
  model.closeAllConnections()
  model.close()
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-assist-'))
    await rm(base,{recursive:true,force:true,maxRetries:12,retryDelay:200})
  }
}
