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
async function installReader(){
  const dir=path.join(home,'plugins','reader')
  await mkdir(dir,{recursive:true})
  const extension={requires:{capabilities:['services.bindings.v1','services.requiredOperations.v1']},
    frontend:{api:1,permissions:[],views:['titlebar'],requiresServices:{conversation:1},
      serviceContracts:{conversation:{publisher:'local.rmt',contractId:'rmt.conversation/v1'}},
      requiredOperations:{conversation:['targets','send','status','read','history','search','organize','rename','previewPurge','purge','purgeStatus','finishPurge','exportText','exportPackage','previewImport','importCopy','updatePath','locate','previewDropPath','dropPath']},servicePermissions:{conversation:['conversation.read','conversation.send','conversation.manage','conversation.purge','conversation.import']}}}
  const doc={$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',name:'reader',version:'1.0.0',extensions:{'local.rmt.workbench':extension}}
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify(doc))
  await writeFile(path.join(dir,'main.js'),`export async function activate(ctx){
    const service=await ctx.services.discover('conversation',1)
    const button=ctx.views.h('button','','对话')
    let selected,pending
    button.dataset.role='converse'
    button.onclick=async()=>{
      try{
        if(pending){
          const {id,operationId}=pending
          await service.call('purge',pending)
          const receipt=await service.call('status',{operationId})
          if(receipt.method!=='conversation.purge')throw Error('永久删除回执不符')
          await service.call('finishPurge',{id,operationId})
          const state=await service.call('purgeStatus',{id,operationId})
          const trash=await service.call('history',{folder:'trash'})
          button.textContent=[state.state,state.remaining,trash.chats.length,trash.skipped].join(' ')
          return
        }
        if(selected){
          const {id}=selected
          const {text}=await service.call('exportText',selected)
          const packet=await service.call('exportPackage',selected)
          const input={packet,operationId:crypto.randomUUID()}
          const plan=await service.call('previewImport',input)
          const copy=await service.call('importCopy',{...input,confirmation:plan.confirmation})
          const imported=await service.call('read',{id:copy.id})
          if(copy.id===id||plan.messages!==2||imported.importedThrough!==2||imported.messages.some(m=>!text.includes(m.content)))
            throw Error('纯文本副本与已确认范围不符')
          const {revision}=await service.call('organize',{...selected,operationId:crypto.randomUUID(),action:'trash'})
          const request={id,revision,operationId:crypto.randomUUID()}
          const preview=await service.call('previewPurge',request)
          pending={...request,confirmation:preview.confirmation}
          button.textContent=['确认永久删除',preview.title,preview.messages,preview.copies].join(' ')
          return
        }
        const history=await service.call('history',{})
        if(history.chats.length){
          const {id}=history.chats[0]
          const result=await service.call('read',{id})
          const search=await service.call('search',{query:'独立问题'})
          const nameOp=crypto.randomUUID()
          let {revision}=await service.call('rename',{operationId:nameOp,id,revision:result.revision,title:'离线核对'})
          if((await service.call('status',{operationId:nameOp})).method!=='conversation.rename')throw Error('改名回执不符')
          for(const [action,folder] of [['archive','archive'],['trash','trash'],['restore','archive'],['unarchive','active']]){
            const operationId=crypto.randomUUID()
            const moved=await service.call('organize',{operationId,id,revision,action})
            const state=await service.call('status',{operationId})
            const listing=await service.call('history',{folder})
            const hits=await service.call('search',{folder,query:'独立问题'})
            if(moved.folder!==folder||state.state!=='committed'||state.method!=='conversation.organize'||listing.chats[0]?.revision!==moved.revision||listing.chats[0].title!=='离线核对'||!hits.ids.includes(id))
              throw Error('整理状态不符 '+action)
            revision=moved.revision
          }
          const reopened=await service.call('read',{id})
          const branch=await service.call('read',{id,path:reopened.paths[0].id})
          if(branch.messages.at(-1).content!=='delivered-6'||!reopened.paths[0].pinned)throw Error('归档恢复后丢失回答版本')
          const path=branch.paths[0].id
          const origin=await service.call('locate',{id,path,query:'独立问题'})
          if(origin.hits.length!==1||origin.hits[0].path!=='main'||origin.hits[0].position!==1)throw Error('共享消息定位错误')
          const changed=await service.call('updatePath',{id,path,revision,operationId:crypto.randomUUID(),name:'离线版本',pinned:false})
          const plan=await service.call('previewDropPath',{id,path,revision:changed.revision,operationId:crypto.randomUUID()})
          if(plan.paths.length!==1||plan.paths[0]!==path||plan.messages!==1)throw Error('分支预览范围不符')
          selected={id,revision:changed.revision}
          button.textContent=[search.ids.includes(id),reopened.messages.at(-1).content].join(' ')
          return
        }
        const operationId=crypto.randomUUID(),id=crypto.randomUUID()
        const [choice]=(await service.call('targets',{})).targets
        const receipt=await service.call('send',{operationId,id,choice,text:'独立问题'})
        const status=await service.call('status',{operationId})
        const result=await service.call('read',{id})
        const path=crypto.randomUUID()
        const regenerated=await service.call('send',{id,operationId:path,choice,text:'独立问题',basis:result.basis,fork:{through:1,name:'另一个回答',pinned:true}})
        const variant=await service.call('read',{id,path})
        if(regenerated.state!=='done'||variant.paths[0].id!==path||variant.messages.at(-1).content!=='delivered-6')
          throw Error('重新生成未创建独立路径')
        button.textContent=[receipt.state,status.state,result.messages.at(-1).content].join(' ')
      }catch(error){button.textContent='错误 '+(error.detail||error.message)}
    }
    ctx.views.mount('titlebar',button)
  }`)
}
async function installAnalyst(){
  const dir=path.join(home,'plugins','analyst')
  await mkdir(dir,{recursive:true})
  const extension={requires:{capabilities:['services.bindings.v1','services.requiredOperations.v1']},
    frontend:{api:1,permissions:[],views:['titlebar'],requiresServices:{agent:1},
      serviceContracts:{agent:{publisher:'local.rmt',contractId:'rmt.agent/v1'}},
      requiredOperations:{agent:['targets','run','status','result']},servicePermissions:{agent:['agent.run','agent.status','agent.result']}}}
  const doc={$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',name:'analyst',version:'1.0.0',extensions:{'local.rmt.workbench':extension}}
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify(doc))
  await writeFile(path.join(dir,'main.js'),`export async function activate(ctx){
    const agent=await ctx.services.discover('agent',1)
    const button=ctx.views.h('button','','分析')
    button.dataset.role='analyze'
    button.onclick=async()=>{
      try{
        const operationId=crypto.randomUUID()
        const [choice]=(await agent.call('targets',{})).targets
        const receipt=await agent.call('run',{operationId,choice,steps:['描述','归纳'],budget:{rounds:2,inputBytes:1024,outputBytes:1024}})
        const status=await agent.call('status',{operationId})
        const result=await agent.call('result',{operationId})
        button.textContent=[receipt.state,status.rounds,result.text].join(' ')
      }catch(error){button.textContent='错误 '+(error.detail||error.message)}
    }
    ctx.views.mount('titlebar',button)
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
  await cp(path.join(original,'plugins','rmt-agent-service'),path.join(appDir,'plugins','rmt-agent-service'),{recursive:true})
  await installAnalyst()
  app=await launch({home,port,executable})
  const agentUI=modelManagement(app)
  await agentUI.bind('rmt-agent-service','rmt-model-service','agent')
  await agentUI.bind('analyst','rmt-agent-service')
  await agentUI.click(role('analyze'))
  await agentUI.wait(q(role('analyze'))+'.textContent==="completed 2 delivered-4"')
  assert.equal(calls.length,4)
  assert.deepEqual(calls[3].body.messages,[{role:'user',content:'描述'},{role:'assistant',content:'delivered-3'},{role:'user',content:'归纳'}])
  assert.ok(calls.slice(2).every(call=>call.second&&!call.body.tools))
  console.log('通过：不安装聊天或对话服务，独立工作区委托智能体连接模型，两轮后按原任务读取结果')
  await app.close()
  await cp(path.join(original,'plugins','rmt-conversation-service'),path.join(appDir,'plugins','rmt-conversation-service'),{recursive:true})
  await installReader()
  app=await launch({home,port,executable})
  const reader=modelManagement(app)
  await reader.bind('rmt-conversation-service','rmt-model-service','conversation')
  await reader.bind('reader','rmt-conversation-service')
  await reader.click(role('converse'))
  await reader.wait(q(role('converse'))+'.textContent==="done committed delivered-5"')
  assert.equal(calls.length,6)
  assert.deepEqual(calls[4].body.messages,[{role:'user',content:'独立问题'}])
  assert.ok(calls[4].second&&!calls[4].body.tools)
  assert.deepEqual(calls[5].body.messages,[{role:'user',content:'独立问题'}])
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
  await app.close()
  app=await launch({home,port,executable})
  const offline=modelManagement(app)
  await offline.click(role('converse'))
  await offline.wait(q(role('converse'))+'.textContent==="true delivered-5"')
  assert.equal(calls.length,6)
  console.log('通过：独立工作区绑定对话服务，模型连接删除后重启仍可搜索、归档、移入回收站、恢复和读取正文')
  await offline.click(role('converse'))
  await offline.wait(q(role('converse'))+'.textContent==="确认永久删除 离线核对 3 0"')
  await offline.click(role('converse'))
  await offline.wait(q(role('converse'))+'.textContent==="cleared 0 0 0"')
  assert.equal(calls.length,6)
  console.log('通过：独立工作区预览临时对话清理范围，单独确认后核对永久删除回执和清理状态')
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
