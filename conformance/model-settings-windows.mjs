import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'
import {copyFile,cp,mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch} from './windows.mjs'
import {modelManagement} from './model-management.mjs'
import {fixtureData} from './plugin-data.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_TEST_DISTRIBUTION,'1')
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-model-')),home=path.join(base,'home'),appDir=path.join(base,'app')
const original=path.dirname(process.env.RMT_WORKBENCH_EXE)
const executable=path.join(appDir,'rmt-workbench.exe'),port=9644
const packages=['rmt-workbench-ui.zip','rmt-model-settings.zip','rmt-model-service'].sort()
const calls=[],key='demo-'+randomUUID(),other='demo-'+randomUUID()
const server=createServer(async(req,res)=>{
  let text=''
  for await(const chunk of req)text+=chunk
  calls.push({url:req.url,body:JSON.parse(text),first:req.headers.authorization==='Bearer '+key,second:req.headers.authorization==='Bearer '+other})
  res.writeHead(200,{'content-type':'application/json'})
  res.end(JSON.stringify({choices:[{message:{role:'assistant',content:'delivered-'+calls.length},finish_reason:'stop'}]}))
})
let app
async function installClient(){
  const dir=path.join(home,'plugins','probe')
  await mkdir(dir,{recursive:true})
  const extension={requires:{capabilities:['services.bindings.v1','services.requiredOperations.v1']},
    frontend:{api:1,permissions:[],views:['titlebar'],requiresServices:{model:1},
      serviceContracts:{model:{publisher:'local.rmt',contractId:'rmt.model/v1'}},
      requiredOperations:{model:['targets','generate','generationStatus']},servicePermissions:{model:['model.infer']}}}
  const doc={$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',name:'probe',version:'1.0.0',extensions:{'local.rmt.workbench':extension}}
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify(doc))
  await writeFile(path.join(dir,'main.js'),`export async function activate(ctx){
    const model=await ctx.services.discover('model',1)
    let target
    for(const id of ['read','run','denied']){
      const button=ctx.views.h('button','',id)
      button.dataset.role='probe-'+id
      button.onclick=async()=>{
        try{
          if(id==='read'){
            const offers=(await model.call('targets',{})).targets
            if(offers.some(o=>o.key||o.credential||o.target.apiKey))throw Error('credential')
            target=offers.find(t=>t.primary)?.target
            button.textContent=target?.model||'empty'
            button.title=target?.recipient||''
          }else if(id==='denied'){
            if(model.supports('connections'))throw Error('unexpected capability')
            try{await model.call('connections',{});button.textContent='allowed'}catch{button.textContent='denied'}
          }else{
            const operationId=crypto.randomUUID()
            const answer=await model.call('generate',{target,operationId,messages:[{role:'user',text:'approved text'}]})
            const receipt=await model.call('generationStatus',{operationId})
            button.textContent=answer.text+' '+receipt.state
          }
        }catch(e){button.textContent='error '+(e.code||e.message)}
      }
      ctx.views.mount('titlebar',button)
    }
  }`)
}
try{
  await mkdir(path.join(appDir,'plugins'),{recursive:true})
  for(const f of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(original,f),path.join(appDir,f))
  for(const f of packages)await cp(path.join(original,'plugins',f),path.join(appDir,'plugins',f),{recursive:true})
  assert.deepEqual((await readdir(path.join(appDir,'plugins'))).sort(),packages)
  await installClient()
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve))
  const endpoint='http://127.0.0.1:'+server.address().port+'/v1'
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port,executable})
  const {q,ui,wait,role,dialog,click,action,save,toggle,choose,bind,open,close}=modelManagement(app)
  await toggle('rmt-model-settings',false)
  await choose('rmt-model-settings','rmt-model-service',true)
  await bind('rmt-model-settings')
  await open()
  await save({base:endpoint,key})
  await close()
  await bind('probe')
  const btn=id=>q(role('probe-'+id))
  const read=async()=>{
    await click(role('probe-read'))
    await wait(btn('read')+'?.textContent==="sample"&&!!'+btn('read')+'.title')
    return ui(btn('read')+'.title')
  }
  const run=async text=>{
    await click(role('probe-run'))
    await wait(btn('run')+'?.textContent==='+JSON.stringify(text))
  }
  const originalRecipient=await read()
  await click(role('probe-denied'))
  await wait(btn('denied')+'?.textContent==="denied"')
  await run('delivered-1 committed')
  assert.equal(calls.length,1)
  assert.ok(calls[0].first)
  assert.equal(calls[0].url,'/v1/chat/completions')
  assert.deepEqual(calls[0].body.messages,[{role:'user',content:'approved text'}])
  assert.equal(calls[0].body.tools,undefined)
  console.log('PASS independent provider and configuration page, SDK inference only, no chat or automation installed')
  await open()
  await save({edit:true,key:other,base:endpoint})
  await close()
  await run('error connectionChanged')
  assert.equal(calls.length,1)
  await read()
  await wait(btn('read')+'.title!=='+JSON.stringify(originalRecipient))
  await run('delivered-2 committed')
  assert.ok(calls[1].second)
  const file=path.join(fixtureData(home,'rmt-model-service','service'),'data','connections.json')
  const disk=await readFile(file,'utf8')
  for(const secret of [key,other,'approved text'])assert.ok(!disk.includes(secret)&&!JSON.stringify(app.logs).includes(secret))
  console.log('PASS account rotation invalidates the prepared selection at the same endpoint, no key or prompt in profile or logs')
  await app.close()
  app=await launch({home,port,executable})
  const restored=modelManagement(app)
  await restored.open()
  await restored.action('edit-connection')
  await restored.action('remove-connection')
  await restored.action('commit-connection')
  await restored.wait(q(dialog+'.notice')+'?.textContent.includes("连接已删除")')
  assert.equal(JSON.parse(await readFile(file,'utf8')).entries.length,0)
  await restored.close()
  await restored.click(role('probe-read'))
  await restored.wait(btn('read')+'?.textContent==="empty"')
  assert.equal(calls.length,2)
  console.log('PASS restart restores the original binding and connection, deleting it drops later offers')
}catch(e){
  if(app)console.error('UI',await app.main.eval('document.body.innerText.slice(-800)').catch(()=>'<closed>'),
    'approvals',app.reviews?.map(r=>r.kind),'stderr',app.logs.stderr?.slice(-450))
  throw e
}finally{
  server.closeAllConnections()
  server.close()
  await app?.close()
  await rm(base,{recursive:true,force:true,maxRetries:12,retryDelay:150})
}
