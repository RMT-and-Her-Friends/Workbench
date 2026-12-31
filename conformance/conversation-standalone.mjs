import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {createInterface} from 'node:readline'
import {mkdtemp,rm,mkdir,writeFile,readFile,access} from 'node:fs/promises'
import {randomUUID} from 'node:crypto'
import {tmpdir} from 'node:os'
import path from 'node:path'
const root=await mkdtemp(path.join(tmpdir(),'conversation-only-'))
const exe=path.join(process.env.CARGO_TARGET_DIR,'debug','rmt-conversation-service'+(process.platform==='win32'?'.exe':''))
const target={connection:randomUUID(),recipient:'b'.repeat(64),revision:'c'.repeat(64),base:'http://127.0.0.1:9999/v1',model:'sample',images:false,tools:false}
const id=randomUUID(),operationId=randomUUID(),requests=[]
async function session(online,test,interrupt=false){
  const child=spawn(exe,['--serve'],{stdio:['pipe','pipe','inherit'],windowsHide:true})
  await once(child,'spawn')
  const exit=once(child,'close'),lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  const next=async()=>{const row=await lines.next();assert.ok(!row.done);return JSON.parse(row.value)}
  const send=data=>child.stdin.write(JSON.stringify(data)+'\n')
  const timer=setTimeout(()=>child.kill(),15000)
  try{
    send({api:1,version:1,registration:1,service:'conversation',taskSource:'conversation',taskAdmission:1,taskIdentity:1,permissions:['data.private'],
      storage:{version:1,id:'a'.repeat(64),directory:root}})
    assert.equal((await next()).op,'ready')
    let serial=0
    await test(async function call(method,params,whileWaiting,epoch='page'){
      const requestId=++serial
      send({id:requestId,epoch,callerScope:'d'.repeat(64),serviceClient:online,method:'conversation.'+method,params})
      for(;;){
        const frame=await next()
        if(frame.op==='task'){
          if(frame.start)send({taskAdmission:{request:frame.id,state:'active',taskId:'test-'+serial}})
          continue
        }
        if(frame.op==='service'){
          assert.ok(online)
          assert.equal(frame.service,'model')
          let value
          if(!frame.operation)value={service:'model',version:1,plugin:'independent',stamp:'s',activation:'a',instance:'i',operations:['targets','generate']}
          else if(frame.operation==='targets')value={targets:[{target,label:'独立连接',primary:true}]}
          else{
            assert.equal(frame.operation,'generate')
            requests.push(frame.params.messages)
            if(interrupt){
              child.kill()
              await exit
              return {interrupted:true}
            }
            value={text:'回答'+requests.length,calls:[]}
            if(whileWaiting)await whileWaiting((method,p)=>call(method,p,null,'second'))
          }
          send({rpc:frame.rpc,result:{value}})
          continue
        }
        assert.equal(frame.id,requestId)
        return frame
      }
    })
    if(interrupt)return
    send({shutdown:true})
    child.stdin.end()
    assert.deepEqual(await exit,[0,null])
  }finally{clearTimeout(timer);if(child.exitCode===null)child.kill()}
}
try{
  await session(true,async call=>{
    const [choice]=(await call('targets',{})).value.targets
    const params={id,operationId,choice,text:'问题一'}
    const first=await call('send',params)
    assert.equal(first.value?.state,'done',JSON.stringify(first))
    const second=await call('send',{...params,operationId:randomUUID(),revision:first.value.revision,text:'问题二'})
    assert.equal(second.value?.state,'done',JSON.stringify(second))
    assert.deepEqual(requests,[[{role:'user',text:'问题一'}],[{role:'user',text:'问题二'}]])
  })
  await session(false,async call=>{
    assert.equal((await call('status',{operationId})).value.state,'committed')
    assert.equal((await call('history',{})).value.chats[0].id,id)
    assert.deepEqual((await call('search',{query:'回答2'})).value.ids,[id])
    assert.deepEqual((await call('read',{id})).value.messages.map(m=>m.content),['问题一','回答1','问题二','回答2'])
  })
  const archiveOp=randomUUID()
  await session(false,async call=>{
    const before=(await call('read',{id})).value
    const nameOp=randomUUID()
    const changed=await call('rename',{operationId:nameOp,id,revision:before.revision,title:'离线重命名'})
    const revision=changed.value?.revision
    assert.ok(revision&&revision!==before.revision,JSON.stringify(changed))
    assert.equal((await call('status',{operationId:nameOp})).value.method,'conversation.rename')
    const result=await call('organize',{operationId:archiveOp,id,revision,action:'archive'})
    assert.equal(result.value?.folder,'archive',JSON.stringify(result))
    assert.deepEqual((await call('history',{})).value.chats,[])
    assert.deepEqual((await call('search',{query:'回答2'})).value.ids,[])
  })
  await session(false,async call=>{
    assert.equal((await call('status',{operationId:archiveOp})).value.state,'committed')
    const [archived]=(await call('history',{folder:'archive'})).value.chats
    assert.equal(archived.id,id)
    assert.equal(archived.title,'离线重命名')
    assert.deepEqual((await call('search',{folder:'archive',query:'回答2'})).value.ids,[id])
    const trash=await call('organize',{operationId:randomUUID(),id,revision:archived.revision,action:'trash'})
    assert.equal(trash.value.folder,'trash')
    assert.deepEqual((await call('history',{folder:'archive'})).value.chats,[])
  })
  await session(false,async call=>{
    const [deleted]=(await call('history',{folder:'trash'})).value.chats
    const restored=await call('organize',{operationId:randomUUID(),id,revision:deleted.revision,action:'restore'})
    assert.equal(restored.value.folder,'archive')
    const active=await call('organize',{operationId:randomUUID(),id,revision:restored.value.revision,action:'unarchive'})
    assert.equal(active.value.folder,'active')
    assert.equal((await call('read',{id})).value.messages.length,4)
    assert.equal(requests.length,2)
  })
  console.log('离线归档、分区搜索、回收站恢复原归档状态和原文通过')
  const interrupted=randomUUID(),attempt=randomUUID()
  await session(true,async call=>{
    const [choice]=(await call('targets',{})).value.targets
    const answer=await call('send',{id:interrupted,operationId:attempt,choice,text:'发出后中断'})
    assert.ok(answer.interrupted)
  },true)
  await session(false,async call=>{
    assert.equal((await call('status',{operationId:attempt})).value.state,'committed')
    const {messages}=(await call('read',{id:interrupted})).value
    assert.equal(messages.at(-1).status,'error')
    assert.match(messages.at(-1).error,/待核对/)
    assert.equal(requests.length,3)
  })
  console.log('发出后强制结束独立对话进程，重启保留接纳证据并标记结果待核对')
  const transfer=randomUUID()
  let copy
  await session(false,async call=>{
    const chat=(await call('read',{id})).value
    const source={id,revision:chat.revision}
    const readable=await call('exportText',source)
    assert.match(readable.value?.text??'',/问题一[\s\S]*回答2/,JSON.stringify(readable))
    const packet=(await call('exportPackage',source)).value
    assert.deepEqual(packet,{format:'conversation.text.v1',title:chat.title,messages:chat.messages.map(({role,content,status})=>status?{role,content,status}:{role,content})})
    const input={packet,operationId:transfer}
    const preview=(await call('previewImport',input)).value
    assert.equal(preview.messages,4)
    assert.deepEqual(preview.missing,[])
    const confirmed={...input,confirmation:preview.confirmation}
    copy=(await call('importCopy',confirmed)).value
    assert.ok(copy.id&&copy.id!==id)
    assert.ok((await call('importCopy',confirmed)).error)
  })
  await session(false,async call=>{
    const receipt=(await call('status',{operationId:transfer})).value
    assert.deepEqual(receipt,{...copy,state:'committed',method:'conversation.importCopy'})
    assert.equal((await call('history',{})).value.chats.length,3)
    await call('rename',{...copy,operationId:randomUUID(),title:'独立副本'})
    const chat=(await call('read',{id:copy.id})).value
    assert.equal(chat.title,'独立副本')
    assert.equal(chat.importedThrough,4)
    assert.equal(chat.messages[3].content,'回答2')
    assert.equal(requests.length,3)
  })
  console.log('离线可读导出和纯文本迁移通过，重启后按原操作查询唯一副本')
  const purgeId=randomUUID(),record={id,operationId:purgeId}
  const base=path.join(root,'conversations')
  const file=dir=>path.join(base,dir,id+'.json')
  const original=await readFile(file('chats'),'utf8')
  const index=await readFile(file('history'),'utf8')
  const legacy=JSON.parse(original)
  delete legacy._host
  const exported=path.join(root,'export.json')
  await writeFile(exported,original)
  await session(false,async call=>{
    const {revision}=(await call('read',{id})).value
    const trash=await call('organize',{operationId:randomUUID(),id,revision,action:'trash'})
    await mkdir(path.join(base,'chat-upgrade'),{recursive:true})
    await writeFile(file('chat-upgrade'),JSON.stringify(legacy))
    await writeFile(file('history'),index)
    const request={...record,revision:trash.value.revision}
    const preview=await call('previewPurge',request)
    assert.equal(preview.value?.messages,4,JSON.stringify(preview))
    assert.equal(preview.value.copies,2)
    const commit=await call('purge',{...request,confirmation:preview.value.confirmation})
    assert.equal(commit.value?.state,'pending',JSON.stringify(commit))
    assert.ok((await call('read',{id})).error)
    assert.deepEqual((await call('history',{folder:'trash'})).value,{chats:[],skipped:0})
    assert.ok(!(await readFile(file('chats'),'utf8')).includes('问题一'))
  })
  await session(false,async call=>{
    const receipt=(await call('status',{operationId:purgeId})).value
    assert.equal(receipt.method,'conversation.purge')
    assert.equal((await call('purgeStatus',record)).value.remaining,2)
    assert.equal((await call('finishPurge',record)).value.state,'cleared')
    assert.equal((await call('finishPurge',record)).value.remaining,0)
    for(const dir of ['chat-upgrade','history'])await assert.rejects(access(file(dir)),{code:'ENOENT'})
    assert.equal(await readFile(exported,'utf8'),original)
    assert.equal((await call('read',{id:interrupted})).value.messages[0].content,'发出后中断')
    assert.equal(requests.length,3)
  })
  console.log('永久删除提交后重启，按原范围接续清理索引与备份，保留独立导出和其他对话')
  console.log('独立对话进程两次单条发送，重启后无模型读取历史、回执、搜索和正文通过')
  await session(true,async call=>{
    const {id}=copy
    const [choice]=(await call('targets',{})).value.targets
    const {revision}=(await call('read',{id})).value
    const result=await call('send',{id,revision,choice,text:'本机新问题',operationId:randomUUID()})
    assert.equal(result.value?.state,'done',JSON.stringify(result))
    assert.deepEqual(requests.slice(3),[[{role:'user',text:'本机新问题'}]])
    const chat=(await call('read',{id})).value
    assert.equal(chat.importedThrough,4)
    assert.equal(chat.messages.length,6)
    const readable=(await call('exportText',{id,revision:chat.revision})).value
    assert.match(readable.text,/【导入历史】[\s\S]*回答2[\s\S]*【本机对话】[\s\S]*本机新问题/)
  })
  console.log('原件清理后副本可单独追问，模型仅收到新问题，导入历史与本机回答分开标明')
  const variant=randomUUID(),edited=randomUUID()
  await session(true,async call=>{
    const {id}=copy
    const main=(await call('read',{id})).value
    const [choice]=(await call('targets',{})).value.targets
    const send=(operationId,through,name,text)=>call('send',{id,operationId,revision:main.revision,choice,text,fork:{through,name,pinned:true}})
    const answer=await send(variant,3,'第二个回答','问题二')
    assert.equal(answer.value?.state,'done',JSON.stringify(answer))
    const original=(await call('read',{id})).value
    assert.deepEqual(original.messages,main.messages)
    const other=(await call('read',{id,path:variant})).value
    assert.equal(other.importedThrough,3)
    assert.deepEqual(other.messages.map(m=>m.content),['问题一','回答1','问题二','回答5'])
    assert.equal(other.paths[0].id,variant)
    assert.equal(other.paths[0].pinned,true)
    const changed=await call('send',{id,operationId:edited,path:variant,revision:other.revision,choice,text:'改写旧问题',fork:{through:2,name:'另一条路',pinned:false}})
    assert.equal(changed.value?.state,'done',JSON.stringify(changed))
    const follow=await call('send',{id,path:variant,basis:other.basis,operationId:randomUUID(),choice,text:'接着第二个回答'})
    assert.equal(follow.value?.state,'done',JSON.stringify(follow))
    assert.deepEqual(requests.slice(4).map(r=>r.map(m=>m.text)),[['问题二'],['改写旧问题'],['接着第二个回答']])
  })
  await session(false,async call=>{
    const {id}=copy
    const changed=(await call('read',{id,path:edited})).value
    assert.equal(changed.importedThrough,2)
    assert.deepEqual(changed.messages.map(m=>m.content),['问题一','回答1','改写旧问题','回答6'])
    const packet=(await call('exportPackage',{id,path:edited,revision:changed.revision})).value
    assert.deepEqual(packet.messages.map(m=>m.content),changed.messages.map(m=>m.content))
    assert.deepEqual((await call('search',{query:'接着第二个回答'})).value.ids,[id])
    assert.equal((await call('history',{})).value.chats.filter(c=>c.id===id).length,1)
    assert.equal((await call('read',{id})).value.messages[3].content,'回答2')
    assert.equal((await call('read',{id,path:variant})).value.messages[5].content,'回答7')
  })
  console.log('重生成和改写旧问题保留原路径，独立追问、分支搜索及指定路径导出通过')
  await session(true,async call=>{
    const {id}=copy
    const [choice]=(await call('targets',{})).value.targets
    const root=(await call('read',{id})).value
    const branch=(await call('read',{id,path:edited})).value
    const send=(path,basis,text)=>({id,path,basis,text,choice,operationId:randomUUID()})
    const outer=await call('send',send('main',root.basis,'先发后回'),async second=>{
      assert.equal((await second('read',{id})).value.messages.at(-1).status,'streaming')
      assert.equal((await second('read',{id,path:edited})).value.messages.at(-1).status,'done')
      const result=await second('send',send(edited,branch.basis,'后发先回'))
      assert.equal(result.value?.state,'done',JSON.stringify(result))
    })
    assert.equal(outer.value?.state,'done',JSON.stringify(outer))
  })
  await session(false,async call=>{
    const {id}=copy
    assert.equal((await call('read',{id})).value.messages.at(-1).content,'回答8')
    assert.equal((await call('read',{id,path:edited})).value.messages.at(-1).content,'回答9')
  })
  console.log('两条路径独立生成，模型逆序返回，重启后各自保留最终结果')
  await session(true,async call=>{
    const {id}=copy
    const [choice]=(await call('targets',{})).value.targets
    const {revision}=(await call('read',{id})).value
    const renamed=await call('updatePath',{id,path:variant,revision,operationId:randomUUID(),name:'临时版本',pinned:false})
    assert.ok(renamed.value?.revision,JSON.stringify(renamed))
    const current=(await call('read',{id,path:variant})).value
    assert.equal(current.paths[0].name,'临时版本')
    assert.equal(current.paths[0].pinned,false)
    const dependent=randomUUID()
    const next=await call('send',{id,choice,path:variant,basis:current.basis,text:'依赖新回答',operationId:dependent,fork:{through:4,name:'基于第二版',pinned:true}})
    assert.equal(next.value?.state,'done')
    const locate=async(query,path)=> (await call('locate',{id,query,path})).value.hits
    assert.deepEqual(await locate('问题一'),[{path:'main',position:1}])
    assert.deepEqual(await locate('回答5',dependent),[{path:variant,position:4}])
    assert.deepEqual(await locate('回答5',edited),[])
    const request={id,revision:next.value.revision,path:variant,operationId:randomUUID()}
    const preview=(await call('previewDropPath',request)).value
    assert.deepEqual(preview.paths,[variant,dependent])
    assert.equal(preview.messages,5)
    const receipt=await call('dropPath',{...request,confirmation:preview.confirmation})
    assert.ok(receipt.value?.revision,JSON.stringify(receipt))
    assert.equal((await call('status',{operationId:request.operationId})).value.method,'conversation.dropPath')
  })
  await session(false,async call=>{
    const {id}=copy
    const retained=(await call('read',{id,path:edited})).value
    assert.deepEqual(retained.paths.map(p=>[p.id,p.parent]),[[edited,'main']])
    assert.equal(retained.messages.at(-1).content,'回答9')
    assert.deepEqual((await call('search',{query:'依赖新回答'})).value.ids,[])
    assert.equal((await call('read',{id})).value.messages.at(-1).content,'回答8')
  })
  console.log('定位共享消息只返回原位置，删除分支只清除实际依赖，重启保留更早分叉的完整路径')
}finally{await rm(root,{recursive:true,force:true})}
