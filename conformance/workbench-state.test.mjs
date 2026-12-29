import test from 'node:test'
import {readFileSync} from 'node:fs'
import {setImmediate as tick} from 'node:timers/promises'
import assert from 'node:assert/strict'
import {setTimeout as delay} from 'node:timers/promises'
import {catalogOrder,finishWrites,migrateWorkspaceStorage} from '../ui/workbench-state.js'
import {historyReader,historySearch} from '../packs/chat/history.js'
import {draftBook} from '../packs/chat/drafts.js'

// Exercise the shipped event handlers without starting a WebView or model.
// IPC snapshots the payload at dispatch, as protocol.js does via JSON.
const app = readFileSync(new URL('../packs/chat/main.js',import.meta.url),'utf8')
function handlers(from,to) {
  const start = app.indexOf(from), end = app.indexOf(to,start+1)
  assert.ok(start >= 0 && end > start,from)
  return app.slice(start,end)
}
function conversation(host, reviewAction) {
  const chat = {id:'a',title:'example',created:1,updated:1,messages:[
    {role:'user',content:'question'}, {role:'assistant',content:'original',status:'done'}
  ]}
  const noop = ()=>{}, button = {}, calls = [], disk = [], events = new Map()
  const drafts = draftBook({storage:()=>({length:0,setItem:noop,removeItem:noop}),report:assert.fail})
  let accept
  const env = {
    request:async (method,params)=>{
      calls.push(method)
      const snapshot = structuredClone(params)
      const result = await host(method,snapshot)
      if (method === 'ai.prepare') return result ?? {ticket:'one-use'}
      if (method === 'ai.generate') return result ?? {title:chat.title,revision:'started'}
      if (method === 'ai.put') {
        disk.push(snapshot)
        return {revision:String(disk.length)}
      }
      return result
    },
    active:chat,chats:[chat],composer:{value:'',focus:noop},history:{cancel:noop},search:{},nav:{},
    editingPrompts:new WeakSet(),reviewAction,
    writes:new Map(),unsaved:new Set(),deleting:new Set(),jobs:new Map(),drafts,composing:drafts.open(chat),
    settings:{model:'local',base:'local'},follow:false,closing:false,notify:noop,detail:e=>e.message,
    role:()=>button,confirmAction:action=>{accept=action.accept},pendingRevocation:()=>null,
    uuid:()=>'turn',selectedTools:()=>[],cancelAnimationFrame:noop,requestAnimationFrame:()=>1,
    updateStep:(job,step)=>{job.reply.steps=[step]},
    interruptSteps:noop,messages:{lastElementChild:{replaceWith:noop}},renderMessage:noop,
    chatTasks:{update:noop,finish:noop,remove:noop},selectedPlugins:()=>new Set(),
    controls:noop,historyList:noop,show:noop,render:noop,bottom:noop,
    runtimeEvents:{addEventListener:(name,fn)=>events.set(name,fn)}
  }
  const api = Function(...Object.keys(env),[
    '"use strict"',
    handlers('const preparing =','const history ='),
    handlers('function toolSummary(',"role('rename').onclick"),
    handlers("role('delete-chat').onclick",'const sidebar ='),
    'return {save,send,stop}'
  ].join('\n'))(...Object.values(env))
  return {...env,...api,chat,calls,disk,
    emit:(name,data)=>events.get(name)({detail:{id:'turn',...data}}),
    remove:()=>{button.onclick();return accept()},
    close:()=>finishWrites({...env,...api,flushMacros:async()=>true,macrosSaved:()=>true,exit:()=>calls.push('exit')})
  }
}

test('interrupted tool turns require a decision and do not duplicate the instruction on explicit resend',async()=>{
  for (const decision of ['', 'resend-tools', 'summarize-tools']) {
    const requests = []
    const f = conversation(async (method,params)=>{
      if (method === 'ai.generate') requests.push(params)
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
    } else if (decision === 'resend-tools') {
      assert.equal(requests[0].kind,'ask')
      assert.equal(requests[0].content,'question')
      assert.ok(!('messages' in requests[0]))
    } else {
      assert.deepEqual(requests[0].tools,[])
      assert.equal(requests[0].kind,'summary')
      assert.equal(requests[0].content,'')
      assert.ok(!('messages' in requests[0]))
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
    assert.equal(f.calls.includes('ai.stop'),code !== 'stateBusy')
  }
})

test('retry is private until success, including restart, stop racing done, and empty completion',async()=>{
  for (const outcome of ['success','cancel','error','empty']) {
    const f = conversation(async (method,params)=>{
      if (method === 'ai.generate') {
        assert.equal(params.kind,'retry')
        assert.ok(!('messages' in params))
      }
    })
    await f.send(true)
    f.jobs.get(f.chat).lastSaved = 0
    if (outcome !== 'empty') f.emit('ai.delta',{text:'replacement'})
    await f.save(f.chat)
    const restored = {id:'a'}
    await historyReader({request:async()=>f.disk.at(-1),interruptSteps:()=>{},selected:()=>{},report:assert.fail}).open(restored)
    assert.equal(restored.messages.at(-1).content,'original')
    if (outcome === 'cancel') f.stop(f.chat)
    f.emit('ai.done',outcome === 'error' ? {error:'failed'} : {})
    await tick()
    assert.equal(f.disk.at(-1).messages.length,2)
    assert.equal(f.disk.at(-1).messages.at(-1).content,outcome === 'success' ? 'replacement' : 'original')
  }
})

test('a late stop receipt defers to the completed generation',async()=>{
  const f = conversation(async method=>method === 'ai.stop' ? {settled:true} : undefined)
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
  const f = conversation(method=>method === 'ai.put' ? put.promise : remove.promise)
  f.save(f.chat)
  const deletion = f.remove(), close = f.close()
  await tick()
  assert.deepEqual(f.calls,['ai.put'])
  put.reject(new Error('disk full'))
  await tick()
  assert.deepEqual(f.calls,['ai.put','ai.delete'])
  remove.resolve()
  await deletion
  assert.ok(await close)
  assert.deepEqual(f.calls,['ai.put','ai.delete','exit'])
})

test('interrupted retry keeps both the published answer and tool trace, without the approval ticket',async()=>{
  const f = conversation(async()=>{})
  await f.send(true)
  f.emit('ai.tool',{step:{seq:1,state:'success'},ticket:'transient'})
  await tick()
  await f.stop(f.chat)
  await tick()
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
    assert.deepEqual(f.calls,['ai.put','ai.delete','ai.history',...(absent ? ['exit'] : [])])
  }
})

test('search timeout and partial results permit an explicit same-query retry without a render loop',async()=>{
  let attempts = 0, reports = 0, done
  const filter = historySearch({delay:0,request:async()=>{
    if (++attempts === 1) throw new Error('hostTimeout')
    return attempts === 2 ? {ids:['a'],skipped:1} : []
  },report:()=>reports++,changed:()=>{
    filter.search('word',false)
    done()
  }})
  for (const status of ['failed','partial','complete']) {
    const changed = new Promise(resolve=>{done=resolve})
    filter.search('word')
    assert.equal(filter.status,'searching')
    await changed
    assert.equal(filter.status,status)
    assert.equal(filter.skipped,status === 'partial' ? 1 : 0)
    assert.equal(filter.matches({id:'a',title:''}),status === 'partial')
    assert.ok(filter.matches({id:'b',title:'word'}))
  }
  assert.equal(reports,1)
  assert.equal(attempts,3)
})

test('catalog revision wins over both late startup and plugin replies',()=>{
  const accept = catalogOrder()
  assert.ok(accept(3))
  for (const earlier of [3,1,2,undefined]) assert.ok(!accept(earlier))
  assert.ok(accept(4))
})

test('exit rechecks macro edits after waiting for a slow chat write',async()=>{
  const wait = Promise.withResolvers()
  let clean = true, exited = false
  const writes = new Map([[1,wait.promise]])
  const close = finishWrites({flushMacros:async()=>true, macrosSaved:()=>clean, writes,
    unsaved:new Set(),save:()=>{},exit:()=>{exited=true}})
  await delay(0)
  clean = false
  writes.clear()
  wait.resolve()
  assert.equal(await close,false)
  assert.equal(exited,false)
})

test('exit waits for the retry of the latest unsaved chat',async()=>{
  const unsaved = new Set(['a'])
  const order = []
  const clean = await finishWrites({flushMacros:async()=>true,macrosSaved:()=>true,
    writes:new Map(),unsaved,save:async chat=>{ await delay(0);unsaved.delete(chat);order.push('write') },
    exit:()=>order.push('exit')})
  assert.ok(clean)
  assert.deepEqual(order,['write','exit'])
})

test('a failed macro flush still retries unsaved chats and prevents implicit exit',async()=>{
  const unsaved=new Set(['a'])
  assert.equal(await finishWrites({flushMacros:async()=>false,writes:new Map(),unsaved,
    save:async chat=>unsaved.delete(chat),macrosSaved:()=>true,exit:assert.fail}),false)
  assert.equal(unsaved.size,0)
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

test('late disk search cannot override a new query or edits in memory',async()=>{
  const first=Promise.withResolvers(),second=Promise.withResolvers()
  let renders=0
  const filter=historySearch({delay:0,report:assert.fail,changed:()=>renders++,
    request:(_,p)=>p.query==='old'?first.promise:second.promise})
  filter.search('old')
  await delay(5)
  filter.search('new')
  await delay(5)
  second.resolve(['b'])
  await delay(0)
  first.resolve(['a'])
  await delay(0)
  assert.equal(renders,1)
  assert.ok(filter.matches({id:'b',title:''}))
  assert.ok(!filter.matches({id:'a',title:''}))
  assert.ok(!filter.matches({id:'b',title:'',messages:[{content:'edited'}]}))
  assert.ok(filter.matches({id:'a',title:'',messages:[{content:'NEW text'}]}))
  filter.search('')
  assert.ok(filter.matches({id:'a',title:''}))
})

test('legacy workspace drafts and layout migrate once and keep newer writes',()=>{
  const draft='ai.drafts.v1.a',sidebar='sidebar.macroActions'
  const chat='workbench.plugin.8:rmt-chat.storage.'+draft
  const macro='workbench.plugin.9:rmt-macro.storage.'+sidebar
  const db={[draft]:'old',[sidebar]:'true',[macro]:'"new"',unrelated:'local',
    getItem(key){return this[key]??null},setItem(key,value){this[key]=value}}
  migrateWorkspaceStorage(db)
  assert.equal(db[chat],'"old"')
  assert.equal(db[macro],'"new"')
  delete db[chat]
  migrateWorkspaceStorage(db)
  assert.equal(db[chat],undefined)
  assert.equal(db[draft],'old')
  assert.ok(!Object.keys(db).some(k=>k.endsWith('.unrelated')))
})
