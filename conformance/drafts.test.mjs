import test from 'node:test'
import assert from 'node:assert/strict'
import {randomUUID as uuid} from 'node:crypto'
import {draftBook} from '../packs/chat/drafts.js'
import {finishWrites} from '../packs/chat/conversation-writes.js'

function profile() {
  const data = new Map(), warnings = []
  const storage = {
    get length() { return data.size },
    key:i => [...data.keys()][i],
    getItem:k => data.get(k),
    setItem(k,v) {
      if (storage.full) throw new Error('full')
      data.set(k,v)
    },
    removeItem:k => data.delete(k)
  }
  return {data,storage,warnings,load:() => draftBook({uuid,storage:()=>storage,report:m=>warnings.push(m)})}
}

test('new conversations with identical text keep distinct owners across restart, edits and deletion',() => {
  const {data,load} = profile()
  const book = load(), first = book.open(), second = book.open()
  assert.notEqual(first.key,second.key)
  assert.equal(data.size,0)
  for (const entry of [first,second]) book.edit(entry,'同一行\n  🥕 ')
  book.edit(first,' A\n  🥕 ')
  assert.ok(book.flush())
  const next = load()
  assert.equal(next.list().length,2)
  const [changed] = next.list('a')
  assert.equal(changed.key,first.key)
  assert.equal(changed.text,' A\n  🥕 ')
  next.edit(changed,'')
  assert.deepEqual(load().list(),[second])
  assert.equal(profile().load().list().length,0)
})

test('existing chat drafts are separate from unsent conversations and serialized text excludes temporary data',() => {
  const {load,data} = profile()
  const book = load(), draft = book.open(), chat = {id:draft.key.slice(4)}
  const linked = book.open(chat)
  linked.tools = ['never-persist']
  book.edit(linked,'追问')
  book.edit(draft,'新问题')
  assert.ok(book.flush())
  assert.ok(![...data.values()].join('').includes('never-persist'))
  const next = load()
  assert.deepEqual(next.list(),[draft])
  assert.equal(next.open({...chat}).text,'追问')
  assert.ok(next.has(chat))
  next.edit(next.open(chat),'')
  assert.equal(load().has(chat),false)
  assert.deepEqual(load().list(),[draft])
})

test('a malformed record cannot replace another draft or be silently rewritten',() => {
  const {load,data,warnings} = profile()
  const book = load()
  book.edit(book.open(),'可恢复')
  book.flush()
  const bad = [...data.keys()][0].replace(/[a-f0-9-]{36}$/,uuid())
  data.set(bad,'not json')
  data.set('sidebar.right','closed')
  const restored = load()
  assert.equal(warnings.length,1)
  assert.deepEqual(restored.list(),book.list())
  restored.edit(restored.list()[0],'')
  assert.equal(data.get(bad),'not json')
  assert.equal(data.get('sidebar.right'),'closed')
})

test('exit flushes the last keystroke and remains blocked while changes only exist in memory',async () => {
  const {load,storage,warnings} = profile()
  const book = load(), first = book.open(), second = book.open()
  book.edit(first,'可删除')
  book.flush()
  storage.full = true
  book.edit(second,'未保存')
  book.edit(first,'')
  assert.deepEqual(load().list(),[])
  const close = () => finishWrites({flushDrafts:book.flush,writes:new Map(),unsaved:new Set(),save:assert.fail})
  assert.equal(await close(),false)
  assert.equal(warnings.length,1)
  assert.deepEqual(book.list(),[second])
  storage.full = false
  book.edit(second,'最后一次输入')
  assert.equal(await close(),true)
  assert.deepEqual(load().list(),[second])
})

test('drafts leave the frame on first input, coalesce only outstanding writes and drain the last edit', async()=>{
  const {load,storage,data,warnings}=profile()
  const store=storage.setItem, deleteItem=storage.removeItem
  const calls=[]
  storage.setItem=(key,value)=>new Promise((resolve,reject)=>calls.push({
    value:JSON.parse(value).text,ok:()=>{store(key,value);resolve()},reject}))
  storage.removeItem=key=>new Promise(resolve=>calls.push({value:null,ok:()=>{deleteItem(key);resolve()}}))
  const book=load(), first=book.open(), second=book.open()
  book.edit(first,'one')
  assert.equal(calls[0].value,'one')
  for(let i=0;i<200;i++)book.edit(first,'next'+i)
  book.edit(first,'latest')
  book.edit(second,'unrelated')
  assert.equal(calls.length,2)
  assert.ok(!book.saved())
  book.edit(second,'')
  let done=false
  const flush=finishWrites({flushDrafts:book.flush,writes:new Map(),unsaved:new Set(),save:assert.fail}).then(ok=>done=ok)
  calls[0].ok()
  calls[1].ok()
  await Promise.resolve()
  assert.deepEqual(calls.map(c=>c.value),['one','unrelated','latest',null])
  assert.equal(done,false)
  calls[3].ok()
  calls[2].ok()
  assert.ok(await flush)
  assert.equal(data.size,1)
  assert.ok(book.saved())
  assert.equal(load().list()[0].text,'latest')
  assert.deepEqual(warnings,[])
})

test('a rejected async draft remains unsaved until an explicit flush succeeds',async()=>{
  const {load,storage,warnings}=profile()
  const real=storage.setItem
  const book=load(), draft=book.open()
  storage.setItem=()=>Promise.reject(Error('full'))
  book.edit(draft,'保留原文')
  assert.equal(await book.flush(),false)
  assert.equal(await finishWrites({flushDrafts:book.flush,writes:new Map(),unsaved:new Set(),save:assert.fail}),false)
  assert.equal(warnings.length,1)
  assert.ok(!book.saved())
  storage.setItem=real
  assert.equal(await book.flush(),true)
  assert.equal(load().list()[0].text,'保留原文')
})

test('同一对话的两个工作区分别编辑和提交，重启后另一份同文草稿仍在',()=>{
  const {load,data}=profile(),chat={id:uuid()}
  const old='ai.drafts.v1.chat.'+chat.id
  data.set(old,JSON.stringify({text:'旧草稿',updated:1}))
  const a=load(),b=load(),left=a.open(chat),right=b.open(chat)
  assert.equal(left.text,'旧草稿')
  a.edit(left,'相同输入')
  b.edit(right,'相同输入')
  assert.notEqual(left.key,right.key)
  assert.equal(load().versions(chat).length,2)
  a.edit(left,'')
  assert.equal(load().open(chat).key,right.key)
  assert.equal(data.size,1)
  const c=load(),d=load(),other={id:uuid()}
  c.edit(c.open(other),'甲')
  d.edit(d.open(other),'乙')
  const next=load()
  assert.deepEqual(next.versions(other).map(v=>v.text).sort(),['甲','乙'].sort())
  assert.deepEqual(next.list(),[])
})

test('接续旧版草稿时新版本写入失败仍可从原记录恢复',async()=>{
  const {load,data,storage}=profile(),chat={id:uuid()}
  const old='ai.drafts.v1.chat.'+chat.id
  data.set(old,JSON.stringify({text:'原记录',updated:1}))
  const book=load(),item=book.open(chat)
  storage.full=true
  book.edit(item,'另存内容')
  assert.equal(await book.flush(),false)
  assert.equal(load().open(chat).text,'原记录')
  storage.full=false
  assert.equal(await book.flush(),true)
  assert.equal(load().open(chat).text,'另存内容')
  assert.equal(data.has(old),false)
})

test('重启按原提交核对草稿，接纳只清除原版本，未知时保留',async()=>{
  const {load}=profile()
  const first=load(),a=first.open(),b=first.open(),c=first.open()
  const provider='example@'+ 'a'.repeat(64),chatId=uuid()
  const ids=[uuid(),uuid(),uuid()]
  for(const [i,item] of [a,b,c].entries()){
    first.edit(item,'问题'+i)
    await first.track(item,{provider,operationId:ids[i],chatId})
  }
  first.edit(c,'发送中继续编辑')
  const reload=load(),checked=[]
  await reload.reconcile(provider,async({operationId})=>{
    checked.push(operationId)
    return operationId===ids[0]?{state:'committed',method:'ai.generate',object:chatId}:{state:'unknown'}
  })
  assert.deepEqual(checked.sort(),ids.slice(0,2).sort())
  assert.deepEqual(load().list().map(v=>v.text).sort(),['发送中继续编辑','问题1'].sort())
  assert.equal(load().list('问题1')[0].submission.operationId,ids[1])
})

test('提交编号等待正在写入的正文并单独持久化',async()=>{
  const {load,storage}=profile()
  const write=storage.setItem
  let release
  storage.setItem=(key,value)=>new Promise(resolve=>{
    release=()=>{write(key,value);resolve()}
  })
  const book=load(),item=book.open()
  book.edit(item,'立即发送')
  const submission={provider:'local',operationId:uuid(),chatId:uuid()}
  const tracked=book.track(item,submission)
  const first=release
  first()
  await Promise.resolve()
  assert.notEqual(release,first)
  release()
  await tracked
  assert.deepEqual(load().list()[0].submission,submission)
})
