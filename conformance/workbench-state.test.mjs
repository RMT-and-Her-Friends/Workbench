import test from 'node:test'
import {readFileSync} from 'node:fs'
import {setImmediate as tick} from 'node:timers/promises'
import assert from 'node:assert/strict'
import {catalogOrder,legacyWorkspaceValues,executionChoices,privateDataManagement} from '../sdk/platform/workbench-state.js'
import {historyReader,historySearch} from '../packs/chat/history.js'
import {draftBook} from '../packs/chat/drafts.js'
import {conversationWrites,finishWrites} from '../packs/chat/conversation-writes.js'

import {conversationSession} from '../packs/chat/conversation-session.js'

test('a missing clear acknowledgement queries the exact owner and never repeats the destructive request',async()=>{
  const target={name:'notes',owner:'a'.repeat(64)}
  const query={...target,operation:'b'.repeat(64)}
  const offer={...query,files:3,bytes:276}
  for(const state of ['committed','detached','complete',null]){
    const calls=[]
    const error=Object.assign(Error('lost'),{code:'writeUnknown'})
    const ledger=privateDataManagement(async(method,params)=>{
      calls.push([method,params])
      if(method==='plugins.storage.erasePreview')return offer
      if(method==='plugins.storage.eraseReceipt')return state&&{...query,state}
      throw error
    })
    if(state)assert.equal((await ledger.clear({...target,ignored:'x'})).state,state)
    else await assert.rejects(ledger.clear(target),error)
    assert.deepEqual(calls,[['plugins.storage.erasePreview',target],['plugins.storage.erase',offer],['plugins.storage.eraseReceipt',query]])
    calls.length=0
    if(state==='committed'){
      assert.equal((await ledger.resume({...target,last:{...query,state}})).state,state)
      assert.deepEqual(calls,[['plugins.storage.resumeErase',query],['plugins.storage.eraseReceipt',query]])
    }
  }
})

test('startup offers only new proposals and never remembers a grant in browser state',()=>{
  const old={name:'weather',stamp:'a'.repeat(64),pendingReview:'proposed',enabled:false}
  const other={...old,name:'maps',stamp:'b'.repeat(64)}
  const catalog={plugins:[old,{...old,name:'manual',pendingReview:'individual'},
    {...old,name:'disabled',pendingReview:null},{...old,name:'incompatible',compatible:false},
    {...old,name:'active',enabled:true},other]}
  assert.deepEqual(executionChoices(catalog),[{name:'maps',stamp:other.stamp},{name:'weather',stamp:old.stamp}])
  const saved=JSON.stringify(executionChoices(catalog))
  assert.deepEqual(executionChoices({plugins:[old]},saved),[])
  assert.deepEqual(executionChoices({plugins:[{...old,stamp:other.stamp}]},saved),[{name:'weather',stamp:other.stamp}])
  for(const unreadable of ['{','null','[null]','{}'])
    assert.deepEqual(executionChoices(catalog,unreadable),executionChoices(catalog))
  assert.equal(executionChoices({plugins:Array.from({length:41},(_,i)=>({...old,name:'test-'+i}))}).length,32)
  assert.equal(old.enabled,false)
})

// Exercise the same session used by the WebView. IPC snapshots the payload at dispatch.
function conversation(host, reviewAction, choices={}) {
  const chat = {id:'a',title:'example',created:1,updated:1,messages:[
    {role:'user',content:'question'}, {role:'assistant',content:'original',status:'done'}
  ]}
  const noop = ()=>{}, calls = [], disk = []
  const drafts = draftBook({storage:()=>({length:0,setItem:noop,removeItem:noop}),report:assert.fail})
  const composing=drafts.open(chat), composer={value:''}, profile={model:'local',base:'local'}
  const session = conversationSession({
    request:async (method,params,options)=>{
      calls.push(method)
      const snapshot = structuredClone(params)
      const result = await host(method,snapshot,structuredClone(options))
      if (method === 'ai.prepare') return result ?? {ticket:'one-use'}
      if (method === 'ai.generate') {
        assert.equal(params.serviceWrites,true)
        assert.ok(!('messages' in params))
        return result ?? {title:chat.title,revision:'started'}
      }
      if (method === 'ai.read' && result) disk.push(structuredClone(result))
      if (method === 'ai.rename') {
        assert.ok(!('messages' in params))
        return {revision:String(disk.length)}
      }
      return result
    },
    uuid:()=>'turn',drafts,reviewAction,notify:noop,detail:e=>e.message,
    selection:()=>({owner:chat,item:composing,draft:composer.value,profile,closing:false}),
    tools:{startTools:noop,pendingRevocation:()=>null,selectedTools:()=>[],selectedPlugins:()=>new Set(),
      planTurn:()=>({tools:[]}),consumeSkills:noop,...choices},
    view:{admitted:({consume})=>{if(consume)composer.value=''}}
  })
  return {...session,chat,calls,disk,composing,composer,drafts,
    emit:(name,data)=>session[name.slice(3)]({id:'turn',...data}),
    remove:()=>session.remove(chat),
    async close(){
      const ok=await session.flush()
      if(ok)calls.push('exit')
      return ok
    }
  }
}

test('skill choices accompany only the reviewed send and are consumed after the receipt',async()=>{
  for(const result of ['changed','denied','ok']){
    const skill={id:'sample',context:'first',revision:'one',mode:'manual',resources:[]}
    let current=skill, consumed=0
    const f=conversation(async (method,params,options)=>{
      if(method==='ai.prepare'){
        assert.deepEqual(params.skills,[skill])
        assert.equal(options,undefined)
        if(result==='changed')current={...skill,context:'second'}
      }
      if(method==='ai.generate'){
        assert.equal(consumed,0)
        assert.deepEqual(params.skills,[skill])
        assert.deepEqual(options,{skills:[skill]})
        if(result==='denied')throw Error('cancel')
      }
    },undefined,{
      planTurn:(_chat,kind)=>kind==='ask'?{tools:[],skills:[current]}:{tools:[]},
      consumeSkills:(owner,skills)=>{assert.equal(owner,f.chat);assert.deepEqual(skills,[skill]);consumed++}
    })
    f.composer.value='/demo:check question'
    await f.send()
    assert.deepEqual(f.calls,result==='changed'?['ai.prepare','ai.discard']:['ai.prepare','ai.generate'])
    assert.equal(consumed,result==='ok'?1:0)
    assert.equal(f.composer.value,result==='ok'?'':'/demo:check question')
    assert.equal(JSON.stringify(f.chat).includes('first'),false)
    if(result==='ok')f.emit('ai.done',{})
  }
})

test('interrupted tool turns require a decision and do not duplicate the instruction on explicit resend',async()=>{
  for (const decision of ['', 'resend-tools', 'summarize-tools']) {
    const requests = []
    const f = conversation(async (method,params)=>{
      if (method === 'ai.generate') requests.push(params)
      if (method === 'ai.read') return {...f.chat,revision:'summary',messages:[f.chat.messages[0],{content:'12',steps:last.steps,status:'done'}]}
    },async()=>decision)
    const last = f.chat.messages.at(-1)
    last.steps = [{seq:1,name:'calculate',state:'success',input:'7+5',output:'12'}]
    last.status = 'error'
    f.composer.value = 'question'
    f.drafts.edit(f.composing,f.composer.value)
    await f.send()
    assert.equal(f.drafts.has(f.chat),!decision)
    if (!decision) {
      assert.equal(requests.length,0)
      assert.equal(f.composer.value,'question')
      continue
    }
    assert.ok(!('messages' in requests[0]))
    if (decision === 'resend-tools') {
      assert.equal(requests[0].kind,'ask')
      assert.equal(requests[0].content,'question')
    } else {
      assert.deepEqual(requests[0].tools,[])
      assert.equal(requests[0].kind,'summary')
      assert.equal(requests[0].content,'')
      f.emit('ai.delta',{text:'12'})
      f.emit('ai.done',{})
      await tick()
      assert.deepEqual(f.disk.at(-1).messages.at(-1).steps,last.steps)
    }
  }
})

test('refused or timed-out regeneration never persists a placeholder over the answer',async()=>{
  for (const code of ['stateBusy','hostTimeout','disconnected']) {
    const f = conversation(async method=>{
      if (method === 'ai.generate') throw Object.assign(new Error(code),{code})
    })
    f.send(true)
    await tick()
    assert.equal(f.jobs.size,0)
    assert.equal(f.chat.messages.at(-1).content,'original')
    assert.equal(f.disk.length,0)
    assert.equal(f.calls.includes('ai.stop'),false)
    assert.equal(f.calls.includes('ai.streams'),code !== 'stateBusy')
  }
})

test('retry is private until success, including restart, stop racing done, and empty completion',async()=>{
  for (const outcome of ['success','cancel','error','empty']) {
    const f = conversation(async (method,params)=>{
      if (method === 'ai.read') return {...f.chat,revision:'final',messages:[f.chat.messages[0],{status:'done',content:outcome==='success'?'replacement':'original'}]}
      if (method === 'ai.generate') {
        assert.equal(params.kind,'retry')
        assert.ok(!('messages' in params))
      }
    })
    await f.send(true)
    f.jobs.get(f.chat).lastSaved = 0
    if (outcome !== 'empty') f.emit('ai.delta',{text:'replacement'})
    assert.deepEqual(f.calls,['ai.prepare','ai.generate'])
    const restored = {id:'a'}
    await historyReader({request:async()=>structuredClone(f.chat),interruptSteps:()=>{},selected:()=>{},report:assert.fail}).open(restored)
    assert.equal(restored.messages.at(-1).content,'original')
    if (outcome === 'cancel') f.stop(f.chat)
    f.emit('ai.done',outcome === 'error' ? {error:'failed'} : {})
    await tick()
    assert.equal(f.chat.messages.at(-1).content,outcome === 'success' ? 'replacement' : 'original')
    assert.equal(f.disk.at(-1).messages.length,2)
    assert.equal(f.disk.at(-1).messages.at(-1).content,outcome === 'success' ? 'replacement' : 'original')
  }
})

test('a late stop receipt defers to the completed generation',async()=>{
  const f = conversation(async method=>method === 'ai.stop' ? {settled:true} :
    method==='ai.read'?{...f.chat,revision:'final',messages:[f.chat.messages[0],{content:'completed',status:'done'}]}:undefined)
  await f.send(true)
  f.emit('ai.delta',{text:'completed'})
  await f.stop(f.chat)
  assert.equal(f.jobs.size,1)
  f.emit('ai.done',{})
  await tick()
  assert.equal(f.jobs.size,0)
  assert.equal(f.disk.at(-1).messages.at(-1).content,'completed')
  assert.equal(f.disk.at(-1).messages.at(-1).status,'done')
})

test('delete queues behind the last write and exit waits for deletion without resurrecting the chat',async()=>{
  const put = Promise.withResolvers(), remove = Promise.withResolvers()
  const f = conversation(method=>method === 'ai.rename' ? put.promise : remove.promise)
  f.save(f.chat)
  const deletion = f.remove(), close = f.close()
  await tick()
  assert.deepEqual(f.calls,['ai.rename'])
  put.reject(new Error('disk full'))
  await tick()
  assert.deepEqual(f.calls,['ai.rename','ai.delete'])
  remove.resolve()
  await deletion
  assert.ok(await close)
  assert.deepEqual(f.calls,['ai.rename','ai.delete','exit'])
})

test('interrupted retry keeps both the published answer and tool trace, without the approval ticket',async()=>{
  const f = conversation(async method=>method==='ai.read'?{...f.chat,revision:'trace',
    messages:[...f.chat.messages,{status:'stopped',steps:[{seq:1,state:'success'}]}]}:undefined)
  await f.send(true)
  f.emit('ai.tool',{step:{seq:1,state:'success'},ticket:'transient'})
  await tick()
  await f.stop(f.chat)
  await tick()
  assert.deepEqual(f.calls,['ai.prepare','ai.generate','ai.stop','ai.read'])
  assert.equal(f.chat.messages[2].status,'stopped')
  for (const saved of f.disk) {
    assert.equal(saved.messages[1].content,'original')
    assert.equal(saved.messages[2].steps[0].state,'success')
    assert.ok(!JSON.stringify(saved).includes('transient'))
  }
  assert.equal(f.disk.at(-1).messages.at(-1).status,'stopped')
})

test('uncertain deletion checks disk and never triggers an automatic rewrite',async()=>{
  for (const listing of [null,{chats:[],warning:'partial'},{chats:[{id:'a'}]},{chats:[]}]) {
    const f = conversation(async method=>{
      if (method === 'ai.history' && listing) return listing
      throw new Error('writeUnknown')
    })
    f.drafts.edit(f.composing,'保留追问')
    f.drafts.flush()
    await f.save(f.chat)
    const deletion = f.remove(), close = f.close()
    await deletion
    const absent = !!listing && !listing.warning && !listing.chats.length
    assert.equal(await close,absent)
    assert.equal(f.drafts.has(f.chat),!absent)
    assert.deepEqual(f.calls,['ai.rename','ai.delete','ai.history',...(absent ? ['exit'] : [])])
  }
})

test('search timeout and partial results permit an explicit same-query retry without a render loop',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  let attempts = 0, reports = 0, renders = 0
  const filter = historySearch({request:async()=>{
    if (++attempts === 1) throw new Error('hostTimeout')
    return attempts === 2 ? {ids:['a'],skipped:1} : []
  },report:()=>reports++,changed:()=>{renders++;filter.search('word',false)}})
  for (const status of ['failed','partial','complete']) {
    filter.search('word')
    assert.equal(filter.status,'searching')
    t.mock.timers.runAll()
    await tick()
    assert.equal(filter.status,status)
    assert.equal(filter.skipped,status === 'partial' ? 1 : 0)
    assert.equal(filter.matches({id:'a',title:''}),status === 'partial')
    assert.ok(filter.matches({id:'b',title:'word'}))
  }
  assert.equal(reports,1)
  assert.deepEqual([attempts,renders],[3,3])
})

test('catalog revision wins over both late startup and plugin replies',()=>{
  const accept = catalogOrder()
  assert.ok(accept(3))
  for (const earlier of [3,1,2,undefined]) assert.ok(!accept(earlier))
  assert.ok(accept(4))
})

test('exit retries unsaved chats and rechecks pending work before returning',async()=>{
  for (const state of ['clean','pending delete','edited during save']) {
    const unsaved = new Set(['a']), deleting = new Set()
    const saved = await finishWrites({
      writes:new Map(),unsaved,deleting,
      async save(chat){
        await tick()
        unsaved.delete(chat)
        if(state==='edited during save')unsaved.add(chat)
        if(state==='pending delete')deleting.add(chat)
      }
    })
    assert.equal(saved,state==='clean',state)
  }
})

test('lazy chat details cannot replace a more recent selection',async()=>{
  const wait = Promise.withResolvers()
  const selected = []
  const a={id:'a'},b={id:'b',messages:[]}
  let requests=0
  const reader=historyReader({
    request:(method,{id})=>{requests++;assert.equal(method,'ai.read');assert.equal(id,'a');return wait.promise},
    interruptSteps:()=>{},selected:row=>selected.push(row.id),report:assert.fail
  })
  const first=reader.open(a), duplicate=reader.open(a)
  await reader.open(b)
  wait.resolve({id:'a',messages:[]})
  await Promise.all([first,duplicate])
  assert.equal(requests,1)
  assert.deepEqual(selected,['b'])
  assert.equal(a.messages,undefined)
})

test('opening a chat restores interrupted steps once and reuses its live object',async()=>{
  const row={id:'a'}
  let reads=0,interrupted=0
  const reader=historyReader({
    request:async()=>{reads++;return {id:'a',messages:[{status:'streaming'}]}},
    interruptSteps:()=>{interrupted++},selected:chat=>assert.equal(chat,row),report:assert.fail
  })
  await reader.open(row)
  await reader.open(row)
  assert.equal(row.messages[0].status,'stopped')
  assert.equal(reads,1)
  assert.equal(interrupted,1)
})

test('late disk search cannot override a new query or edits in memory',async t=>{
  t.mock.timers.enable({apis:['setTimeout']})
  const first=Promise.withResolvers(),second=Promise.withResolvers()
  let renders=0
  const filter=historySearch({report:assert.fail,changed:()=>renders++,
    request:(_,p)=>p.query==='old'?first.promise:second.promise})
  filter.search('old')
  t.mock.timers.runAll()
  filter.search('new')
  t.mock.timers.runAll()
  second.resolve(['b'])
  await tick()
  first.resolve(['a'])
  await tick()
  assert.equal(renders,1)
  assert.ok(filter.matches({id:'b',title:''}))
  assert.ok(!filter.matches({id:'a',title:''}))
  assert.ok(!filter.matches({id:'b',title:'',messages:[{content:'edited'}]}))
  assert.ok(filter.matches({id:'a',title:'',messages:[{content:'NEW text'}]}))
  filter.search('')
  assert.ok(filter.matches({id:'a',title:''}))
})

test('frozen legacy rules preserve newer records and respect an earlier migration marker',()=>{
  const draft='ai.drafts.v1.a',sidebar='sidebar.macroActions'
  const chat='workbench.plugin.8:rmt-chat.storage.'+draft
  const macro='workbench.plugin.9:rmt-macro.storage.'+sidebar
  const db={[draft]:'old',[sidebar]:'true',[macro]:'"new"',unrelated:'local',
    getItem(key){return this[key]??null},setItem:assert.fail}
  const rules=JSON.parse(readFileSync(new URL('../migrations/workspace-storage.json',import.meta.url),'utf8'))
  const read=name=>legacyWorkspaceValues(db,'rmt-'+name,['storage'],rules['rmt-'+name]).storage
  assert.deepEqual(read('macro'),[[sidebar,'new']])
  assert.deepEqual(read('chat'),[[draft,'old']])
  assert.equal(db[chat],undefined)
  assert.deepEqual(legacyWorkspaceValues(db,'other',['storage']).storage,[])
  db['workbench.migrated.workspace.v2.rmt-chat']='1'
  assert.deepEqual(read('chat'),[])
  assert.equal(db[draft],'old')
})

test('回执丢失后接续原生成，保留等待期间重新输入的同文草稿',async()=>{
  const f=conversation(async (method,params)=>{
    if(method==='ai.generate'){
      f.drafts.edit(f.composing,'')
      f.drafts.edit(f.composing,'相同文本')
      throw Object.assign(Error('丢失回执'),{code:'hostTimeout'})
    }
    if(method==='ai.streams')return [{id:'turn',kind:'ask',model:'local',base:'local',tools:[],steps:[],text:'进行中',
      chat:{...f.chat,revision:'accepted',messages:[...f.chat.messages,{role:'user',content:'相同文本'},{role:'assistant',content:'',status:'streaming'}]}}]
  })
  f.composer.value='相同文本'
  f.drafts.edit(f.composing,f.composer.value)
  await f.send()
  assert.deepEqual(f.calls,['ai.prepare','ai.generate','ai.streams'])
  assert.equal(f.chat.messages.at(-1).content,'进行中')
  assert.equal(f.jobs.get(f.chat).id,'turn')
  assert.equal(f.composing.text,'相同文本')
  assert.equal(f.composer.value,'相同文本')
})

test('接纳回执只能消费发送时的草稿版本',async()=>{
  const f=conversation(async method=>{
    if(method==='ai.generate'){
      f.drafts.edit(f.composing,'改写')
      f.drafts.edit(f.composing,'重输')
    }
  })
  f.composer.value='重输'
  f.drafts.edit(f.composing,'重输')
  await f.send()
  assert.equal(f.jobs.size,1)
  assert.equal(f.composing.text,'重输')
  assert.equal(f.composer.value,'重输')
})

test('生成回执不完整时保留输入并查询原生成',async()=>{
  const f=conversation(async method=>method==='ai.generate'?{title:'missing revision'}:undefined)
  f.composer.value='unsent'
  f.drafts.edit(f.composing,'unsent')
  await f.send()
  assert.equal(f.composing.text,'unsent')
  assert.equal(f.chat.messages.at(-1).content,'original')
  assert.equal(f.jobs.size,0)
  assert.deepEqual(f.calls,['ai.prepare','ai.generate','ai.streams','ai.writeStatus'])
})

test('流已结束时凭原提交读取服务保存的回答，不重发',async()=>{
  const f=conversation(async (method,params)=>{
    if(method==='ai.generate')throw Object.assign(Error('丢失回执'),{code:'writeUnknown'})
    if(method==='ai.streams')return []
    if(method==='ai.writeStatus'){
      assert.deepEqual(params,{operationId:'turn'})
      return {state:'committed',method:'ai.generate',object:'a',current:false}
    }
    if(method==='ai.read')return {...f.chat,revision:'final',messages:[...f.chat.messages,
      {role:'user',content:'已提交'},{role:'assistant',status:'done',content:'完整回答'}]}
  })
  f.composer.value='已提交'
  f.drafts.edit(f.composing,'已提交')
  await f.send()
  assert.deepEqual(f.calls,['ai.prepare','ai.generate','ai.streams','ai.writeStatus','ai.read'])
  assert.equal(f.chat.messages.at(-1).content,'完整回答')
  assert.equal(f.composing.text,'')
})

test('a deletion confirmed before the terminal event cannot be resurrected by stream delivery',async()=>{
  const f=conversation(async method=>method==='ai.stop'?{settled:true}:undefined)
  await f.send(true)
  await f.remove()
  f.emit('ai.delta',{text:'late'})
  f.emit('ai.done',{})
  assert.ok(await f.close())
  assert.equal(f.jobs.size,0)
  assert.deepEqual(f.calls,['ai.prepare','ai.generate','ai.stop','ai.delete','exit'])
})
