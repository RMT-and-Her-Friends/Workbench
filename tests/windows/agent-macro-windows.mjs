// 隔离资料、真实 Agent 和宏服务。模型只在回环地址应答，归档工具不应执行。
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import {getTargets,installAgent,launch,setValue,trustFixtureMacro,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
assert.equal(process.env.RMT_TEST_SUITE,'agent-macro')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-agent-macro-')),port=9683
const output=path.resolve('dist/agent-macro')
const from=path.join(home,'downloads'),to=path.join(home,'archive')
const prompt='每天 20:00 把下载目录的文件归档'
const instruction='仅为本机文件归档拟定宏名和触发建议。只返回 JSON 对象，name 是简短名称，time 是每天的 HH:mm，手动时为空字符串。不得提供路径、工具、授权或执行指令。不支持的需求返回空对象。'
const model='fixture',key='TEST_ONLY',sent=[]
const evidence={windows:os.release(),node:process.version,manual:[],reviews:[]}
const server=createServer(async(req,res)=>{
  let body=''
  req.setEncoding('utf8')
  for await(const chunk of req)body+=chunk
  sent.push({method:req.method,url:req.url,auth:req.headers.authorization,body})
  if(sent.length===1)return res.writeHead(503).end()
  const content=JSON.stringify({name:'模型归档',time:'20:00'})
  res.end(JSON.stringify({choices:[{message:{content}}]}))
})
const role=id=>'[data-role="'+id+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const field=id=>role('agent-'+id)
const node=id=>q(field(id))
const read=()=>readFile(macroFile(home,'library.json'),'utf8')
let app,page
const ui=expr=>page.eval(expr)
const call=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+'))')
async function fill(id,value){
  await page.wait(node(id)+'?.getClientRects().length')
  await setValue(page,field(id),value)
}
async function click(id,client=page){
  const el=q(id.startsWith('[')?id:role(id))
  await client.wait(el+'?.getClientRects().length&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
  await client.eval(el+'.click();true')
}
async function editor(){
  page=await app.main.workspace('rmt-macro')
  await page.wait(q(role('home-macro-new'))+'?.disabled===false')
  if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  await ui(`import('./protocol.js').then(({runtimeEvents})=>{
    // Manual launches have no macro.started event. Windows reports the stop key for both modes.
    if(!window.runs)runtimeEvents.addEventListener('macro.hotkey',({detail})=>runs.push(detail.id))
    window.runs=[]
  })`)
}
async function local(){
  await click('macro-agent')
  await fill('prompt',prompt)
  await click('agent-local')
  await page.wait(node('preview')+'?.getClientRects().length')
  assert.equal(await ui(node('name')+'.value'),'下载文件归档')
  assert.equal(await ui(node('time')+'.value'),'20:00')
  for(const id of ['from','to'])assert.equal(await ui(node(id)+'.value'),'')
  await fill('from',from)
  await fill('to',to)
  const text=await ui(node('preview')+'.innerText')
  for(const part of ['步骤 1','rmt-files / files / archive_files','参数有效值','本机建议','手填值',from,to,'每天 20:00（未启用）'])
    assert.ok(text.includes(part),text)
}
async function discard(){
  await click('agent-discard')
  await page.wait('!'+q('#macro-pop[open]'))
}
async function send(approve){
  const endpoint='http://127.0.0.1:'+server.address().port+'/v1/chat/completions'
  if(!await ui(node('external')+'.open'))await click(field('external')+' summary')
  await fill('endpoint',endpoint)
  await fill('model',model)
  await fill('key',key)
  app.expectDraft(['仅向以下接收方发送本次需求和固定说明，可能产生模型费用。不会保存或运行宏。',
    '接收方　'+endpoint,'模型　'+model,'鉴权　使用本次填写的密钥（Bearer）','需求　'+prompt,'固定说明　'+instruction].join('\n'))
  if(!approve)app.denyNextReview('prepared')
  const before=app.reviews.length,count=sent.length
  await click('agent-send')
  await page.wait(node('key')+'.value===""&&!'+node('send')+'.closest("[inert]")')
  const review=app.reviews[before]
  assert.equal(app.reviews.length,before+1,await ui(node('status')+'.textContent'))
  assert.ok(review.matched&&review.approved===approve,review.text)
  evidence.reviews.push(review.approved)
  assert.equal(sent.length,count+Number(approve))
  if(!approve)return
  const {method,url,auth,body}=sent.at(-1)
  assert.equal(method,'POST')
  assert.equal(url,'/v1/chat/completions')
  assert.equal(auth,'Bearer '+key)
  assert.deepEqual(JSON.parse(body),{model,messages:[{role:'system',content:instruction},{role:'user',content:prompt}]})
}
async function manual(name){
  await click('[data-macro-id="original"]')
  await click('macro-title')
  await setValue(page,'#action input',name)
  await click('macro-rename-ok')
  await until('手动改名已保存',async()=>JSON.parse(await read()).items.find(m=>m.id==='original').name===name)
  const states=[]
  for(const [button,state] of [['run','running'],['run-pause','paused'],['run-resume','running'],['stop','stopped']]){
    await click('macro-'+button)
    await page.wait(q(role('macro-status'))+'.dataset.state==="'+state+'"')
    if(state==='paused'){
      const [{start}]=await call('macro.instances')
      assert.equal(start.macroId,'original')
      assert.deepEqual(await ui('runs'),[start.id])
    }
    states.push(state)
  }
  assert.equal(await ui('runs.length'),1)
  evidence.manual.push({name,states})
}
async function uninstall(){
  const main=app.main,row='[data-plugin="plugin-agent"] '
  await main.eval("document.querySelector('.workspace-tabs button').click();true")
  await click('updates',main)
  await click(row+role('updates-disable'),main)
  await main.wait('!!'+q(row+role('updates-enable'))+'||!!'+q(role('updates-confirm')))
  if(await main.eval('!!'+q(role('updates-confirm'))))await click('updates-confirm',main)
  await click(row+role('updates-remove'),main)
  await click('updates-confirm',main)
  await main.wait('!document.querySelector(".updates-body").inert&&!'+q(row.trim()))
  await click('updates-close',main)
  assert.ok(await main.eval("import('./protocol.js').then(m=>m.request('updates.status',{})).then(r=>!r.plugins.some(p=>p.name==='plugin-agent'))"))
}

try{
  const item={kind:'macro',id:'original',name:'原宏',parent:null,steps:[
    {kind:'variable',id:'hold',scope:'shared',name:'等待放行',op:'wait',value:true,timeoutMs:120000}]}
  const store=createMacroStore(home)
  for(const dir of [store,from,to])await mkdir(dir)
  await writeFile(path.join(store,'library.json'),JSON.stringify({version:1,items:[item]}))
  await writeFile(path.join(from,'private.txt'),'私有日志')
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port})
  evidence.agent=(await installAgent(app.main)).sha256
  await editor()
  await trustFixtureMacro(ui,'original')
  const first=await read()
  await local()
  await fill('time','')
  await fill('name','待放弃的归档')
  assert.match(await ui(node('preview')+'.innerText'),/触发　手动/)
  await discard()
  assert.equal(await read(),first)
  assert.equal(sent.length,0)
  assert.deepEqual(await ui('runs'),[])

  // 先填写私有目录，再返回修改需求。核对外发时不得自动带上本地参数。
  await local()
  await click('agent-back')
  await send(false)
  await send(true)
  assert.match(await ui(node('status')+'.textContent'),/503/)
  assert.equal(await ui(node('prompt')+'.value'),prompt)
  await discard()
  assert.equal(await read(),first)
  await manual('模型不可用时手动修改')

  const before=await read()
  const old=JSON.parse(before).items[0]
  await click('macro-agent')
  await fill('prompt',prompt)
  await send(true)
  await page.wait(node('preview')+'?.getClientRects().length')
  assert.equal(await ui(node('name')+'.value'),'模型归档')
  assert.match(await ui(node('preview')+'.innerText'),/模型建议/)
  await fill('from',from)
  await fill('to',to)
  await fill('time','21:05')
  await fill('name','修改后的归档')
  assert.match(await ui(node('preview')+'.innerText'),/手动修改/)
  assert.equal(await read(),before)
  await click('agent-save')
  await page.wait('!'+q('#macro-pop[open]'))
  const {library,revision}=await call('macro.open')
  assert.equal(library.items.length,2)
  assert.deepEqual(JSON.parse(await read()).items.find(m=>m.id===old.id),old)
  const saved=library.items.find(m=>m.id!==old.id)
  assert.equal(saved.name,'修改后的归档')
  assert.equal(saved.steps.length,1)
  const [step]=saved.steps
  assert.equal(step.plugin,'rmt-files')
  assert.equal(step.rawName,'archive_files')
  assert.deepEqual(step.args,{path:from,destination:to})
  const binding=(await call('macro.catalog')).find(t=>t.macroDefinition===step.definition)
  assert.ok(step.definition&&binding)
  assert.equal(saved.triggers.length,1)
  const [{kind,time,enabled}]=saved.triggers
  assert.deepEqual({kind,time,enabled},{kind:'daily',time:'21:05',enabled:false})
  const {trusted,needsTrust}=(await call('macro.permissions',{revision})).rows.find(r=>r.id===saved.id)
  assert.ok(!trusted&&needsTrust)
  assert.equal(await ui('runs.length'),1)
  evidence.saved={id:saved.id,action:step.rawName,kind,time,enabled,trusted,needsTrust}
  await uninstall()
  await editor()
  await page.wait('!'+q(role('macro-agent'))+'?.getClientRects().length')
  await manual('移除 Agent 后手动修改')
  assert.deepEqual((await call('macro.open')).library.items.find(m=>m.id===saved.id),saved)
  assert.equal(await readFile(path.join(from,'private.txt'),'utf8'),'私有日志')
  assert.deepEqual(await readdir(to),[])
  assert.equal(sent.length,2)
  evidence.requests=sent.length
  assert.equal((await app.close()).code,0)
  app=null
  evidence.diagnosis=await (await import('./operation-evidence-windows.mjs')).diagnoseWrite()
  await mkdir(output,{recursive:true})
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：归档草稿可放弃和另存，模型逐次核对，未信任、未触发、未执行，模型不可用或卸载 Agent 后仍可手动操作')
}catch(error){
  if(app)console.error(await ui('['+node('status')+'?.textContent,'+q(role('macro-status'))+'?.textContent]').catch(()=>null),app.logs.stderr)
  throw error
}finally{
  server.close()
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
  }
}
