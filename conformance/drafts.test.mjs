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
