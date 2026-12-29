// Replace both providers under one unmodified distribution-test executable.
// Exercise real ZIP publication, host review, provider selection and cold start.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {once} from 'node:events'
import {copyFile,mkdtemp,mkdir,readFile,writeFile,rm} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {launch,until,getTargets,setValue,trustFixtureMacro} from './windows.mjs'

const root=await mkdtemp(path.join(os.tmpdir(),'rmt-services-'))
const home=path.join(root,'data'),port=9612
const exe=process.env.RMT_WORKBENCH_EXE
const checksum=async file=>createHash('sha256').update(await readFile(file)).digest('hex')
const initial=await checksum(exe)
let app,count=0
const model=createServer(async(req,res)=>{
  for await(const chunk of req)void chunk
  count++
  res.writeHead(200,{'Content-Type':'application/json'})
  res.end(JSON.stringify({id:'test',object:'chat.completion',model:'fixture',choices:[
    {index:0,finish_reason:'stop',message:{role:'assistant',content:'第三方服务正常'}}]}))
})
const rpc=(method,params={})=>app.main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.detail||e.message})))")
const plugins=async()=> (await rpc('tools.catalog')).plugins
const get=async name=>(await plugins()).find(p=>p.name===name)
const toggle=async(name,enabled,deny=false)=>{
  const {stamp}=await get(name)
  const reply=await rpc('plugins.setEnabled',{name,stamp,enabled})
  if(deny){assert.ok(reply.failure);return reply.failure}
  assert.ok(!reply.failure,reply.failure)
  assert.equal((await get(name)).enabled,enabled)
}
const start=async()=>{
  await until('free debugging port',async()=>!(await getTargets(port)).length)
  app=await launch({home,port,readyTimeout:25000})
  assert.ok(app.denyNextReview,'requires isolated distribution test and review fixtures')
}
const pairs=[['macro','example-automation','calc.exe'],['ai','example-model','stream.exe']]
async function install([id,name,filename],version='2.0.0'){
  const src=path.join(path.dirname(exe),'plugins','rmt-'+id+'-service')
  const dir=path.join(root,name)
  await mkdir(path.join(dir,'bin'),{recursive:true})
  const doc=JSON.parse(await readFile(path.join(src,'plugin.json'),'utf8'))
  const spec=doc.extensions['local.rmt.workbench'].runtimeService
  await copyFile(path.join(src,spec.executable),path.join(dir,'bin',filename))
  spec.executable='bin/'+filename
  doc.name=name
  doc.displayName='替代服务 '+id
  doc.version=version
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify(doc))
  const file=path.join(root,name+'.zip')
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-acf',file,'plugin.json',spec.executable],{cwd:dir,windowsHide:true})
  const data=await readFile(file)
  const {ticket,chunk}=await rpc('updates.begin',{kind:'plugin',size:data.length})
  assert.ok(ticket&&chunk)
  for(let offset=0;offset<data.length;offset+=chunk){
    const reply=await rpc('updates.append',{ticket,offset,data:data.subarray(offset,offset+chunk).toString('base64')})
    assert.ok(!reply?.failure,reply?.failure)
  }
  const preview=await rpc('updates.preview',{ticket})
  assert.equal(preview.name,name,JSON.stringify(preview))
  assert.equal(preview.signed,false)
  const result=await rpc('updates.install',{ticket})
  assert.ok(!result.failure,result.failure)
  const installed=await get(name)
  assert.equal(installed.enabled,false)
  assert.equal(installed.version,version)
}
const expectProviders=async()=>{
  const services=await rpc('services.list')
  for(const [id,name] of pairs){
    assert.deepEqual(services.filter(s=>s.name===id).map(s=>s.plugin),[name])
  }
}
async function workspace(id){
  await app.main.wait('!!document.querySelector("button[data-workspace=rmt-'+id+']")')
  return app.main.workspace('rmt-'+id)
}
const role=id=>'[data-role='+id+']'
const control=id=>"document.querySelector('"+role(id)+"')"
async function click(page,id){
  const el=control(id)
  await page.wait(el+'?.getClientRects().length&&!'+el+'.disabled')
  await page.eval(el+'.click();true')
}
try{
  model.listen(0,'127.0.0.1')
  await once(model,'listening')
  await start()
  const editor=await workspace('macro')
  await click(editor,'home-example')
  await click(editor,'macro-run')
  await editor.wait(control('macro-status')+'.dataset.state==="success"')
  const book=path.join(home,'macros','library.json')
  const original=await checksum(book)
  for(const pair of pairs){
    const [id,name]=pair,prior='rmt-'+id+'-service'
    const p=await get(prior)
    assert.equal(p.bundled,false)
    assert.equal(path.resolve(p.path),path.resolve(home,'plugins',prior))
    await install(pair)
    const conflict=await toggle(name,true,true)
    assert.match(conflict,/冲突|停用其他/)
    assert.equal((await get(prior)).enabled,true)
    await toggle(prior,false)
    const result=await rpc('updates.uninstall',{name:prior,stamp:p.stamp})
    assert.ok(!result.failure,result.failure)
    assert.equal(await get(prior),undefined)
    app.denyNextReview('enable')
    assert.match(await toggle(name,true,true),/未批准/)
    assert.ok(!(await rpc('services.list')).some(s=>s.name===id))
    await toggle(name,true)
    const text=app.reviews.at(-1).text
    assert.ok(text.includes('提供服务　'+id)&&text.includes('调用宿主工具'),text)
    if(id==='macro')assert.ok(text.includes('后台启动'))
    else for(const grant of ['本次安装专属的输入槽','密钥','BASE_URL','MODEL','API_KEY']){
      assert.ok(text.includes(grant),'missing declared grant '+grant)
    }
  }
  await expectProviders()
  console.log('PASS unsigned renamed EXEs, reject conflicts and denied approval, uninstall and switch without a host rebuild')
  const replaced=await workspace('macro')
  await replaced.wait("!!document.querySelector('[data-macro-id]')")
  await replaced.eval("document.querySelector('[data-macro-id]').click();true")
  const macroId=await replaced.eval("document.querySelector('[data-macro-id]').dataset.macroId")
  const trust=()=>trustFixtureMacro(expression=>replaced.eval(expression),macroId)
  app.denyNextReview('permission')
  await assert.rejects(trust())
  assert.equal(app.reviews.at(-1).kind,'permission')
  await trust()
  assert.equal(app.reviews.at(-1).kind,'permission')
  await click(replaced,'macro-run')
  await replaced.wait(control('macro-status')+'.dataset.state==="success"')
  assert.equal(await checksum(book),original)
  const chat=await workspace('chat')
  await chat.wait(control('composer')+'?.disabled===false')
  await click(chat,'settings')
  await chat.wait('!!document.querySelector("#settings[open]")')
  await setValue(chat,role('base'),'http://127.0.0.1:'+model.address().port+'/v1')
  await setValue(chat,role('model'),'fixture')
  await click(chat,'save-settings')
  await chat.wait('!document.querySelector("#settings[open]")')
  await setValue(chat,role('composer'),'本机验证')
  await click(chat,'send')
  await chat.wait("document.querySelector('.messages').textContent.includes('第三方服务正常')")
  await until('successful tasks from both providers',async()=>{
    const tasks=await rpc('tasks.snapshot')
    return ['macro','chat'].every(source=>tasks.recent.some(t=>t.source===source&&t.state==='success'))
  })
  assert.equal(count,1)
  console.log('PASS original editor and chat call replacements, prior macro bytes and task results preserved')
  await toggle('example-model',false)
  await install(pairs[1],'2.1.0')
  await toggle('example-model',true)
  await app.close()
  app=null
  await start()
  await expectProviders()
  for(const [id] of pairs)assert.equal(await get('rmt-'+id+'-service'),undefined)
  assert.equal((await get('example-model')).version,'2.1.0')
  const reopened=await workspace('macro')
  const reviewed=app.reviews.length
  await trustFixtureMacro(expression=>reopened.eval(expression),macroId)
  assert.equal(app.reviews.length,reviewed)
  const restored=await workspace('chat')
  await click(restored,'chat-item')
  await restored.wait("document.querySelector('.messages').textContent.includes('第三方服务正常')")
  assert.equal(await checksum(book),original)
  assert.equal(await checksum(exe),initial)
  assert.equal(count,1)
  console.log('PASS independent service upgrade and restart without reinstalling removed providers or replaying AI')
}catch(error){
  if(app)console.error(await app.main.eval("[document.querySelector('.toast')?.textContent,document.body.innerText.slice(0,160)]").catch(()=>null))
  throw error
}finally{
  await app?.close()
  model.closeAllConnections()
  model.close()
  await rm(root,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
