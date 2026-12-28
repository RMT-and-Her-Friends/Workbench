import test from 'node:test'
import assert from 'node:assert/strict'
import {setTimeout as delay} from 'node:timers/promises'
import {catalogOrder, finishWrites, historyReader, historySearch} from '../ui/workbench-state.js'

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
