import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate as tick} from 'node:timers/promises'
import {workspaceFocus,workspaceStartup} from '../../sdk/entry.js'
import {toolCatalog} from '../../sdk/platform/workbench-state.js'

function activation(){
  const lifetime=new AbortController(),errors=[]
  const startup=workspaceStartup(lifetime.signal,['tools.catalog'],e=>errors.push(e.message))
  return {lifetime,errors,startup}
}

test('workspace registrations finish before cold reads, independent of tool discovery',async()=>{
  const {startup,errors,lifetime}=activation(),calls=[]
  const slow=Promise.withResolvers()
  startup.initialize(async signal=>{
    assert.equal(signal,lifetime.signal)
    calls.push('history')
    await slow.promise
    calls.push('streams')
  })
  startup.initialize(()=>calls.push('library'),{tools:true})
  await tick()
  assert.deepEqual(calls,[])
  startup.activate()
  await tick()
  assert.deepEqual(calls,['history'])
  startup.catalog()
  startup.catalog()
  await tick()
  assert.deepEqual(calls,['history','library'])
  slow.resolve()
  await tick()
  assert.deepEqual(calls,['history','library','streams'])
  assert.deepEqual(errors,[])
})

test('a catalog arriving before activation is replayed once and errors stay local',async()=>{
  const {startup,errors}=activation()
  startup.catalog()
  startup.initialize(()=>{throw Error('cold read')},{tools:true})
  startup.activate()
  startup.activate()
  assert.throws(()=>startup.initialize(()=>{}),/激活/)
  await tick()
  assert.deepEqual(errors,['cold read'])
})

test('shutdown defers cold work until resume and a disposed workspace cannot start again',async()=>{
  const {startup,lifetime}=activation(),calls=[]
  startup.initialize(()=>calls.push('first'))
  startup.initialize(()=>calls.push('second'),{tools:true})
  startup.activate()
  startup.pause(true)
  await tick()
  assert.deepEqual(calls,[])
  startup.pause(false)
  await tick()
  assert.deepEqual(calls,['first'])
  startup.catalog()
  lifetime.abort()
  await tick()
  assert.deepEqual(calls,['first'])
  const next=workspaceStartup(new AbortController().signal,[],assert.fail)
  assert.throws(()=>next.initialize(()=>{},{tools:true}),/tools.catalog/)
})

test('tool consumers never receive a partial list and can cancel a pending first read',async()=>{
  const bus=new EventTarget(),seen=[],consumer=new AbortController(),reader=new AbortController()
  let last={toolsReady:false,tools:[]}
  const catalog=toolCatalog(bus,()=>last)
  function publish(detail){last=detail;bus.dispatchEvent(new CustomEvent('catalog',{detail}))}
  assert.equal(catalog.subscribe(value=>seen.push(value),consumer.signal),undefined)
  const pending=catalog.read(consumer.signal)
  const aborted=catalog.read(reader.signal)
  reader.abort()
  await assert.rejects(aborted,{name:'AbortError'})
  publish({toolsReady:false,tools:['partial']})
  assert.deepEqual(seen,[])
  const empty={toolsReady:true,tools:[]}
  publish(empty)
  assert.equal(await pending,empty)
  const next={tools:['ok']}
  publish(next)
  assert.equal(await catalog.read(consumer.signal),next)
  consumer.abort()
  publish(empty)
  assert.deepEqual(seen,[empty,next])
})

function focusFixture(){
  const win=new EventTarget(),life=new AbortController(),calls=[]
  let focused=false,observed,layout
  win.document={hasFocus:()=>focused}
  win.ResizeObserver=class{
    constructor(fn){layout=fn}
    observe(node){observed=node}
    disconnect(){observed=null}
  }
  const handoff=workspaceFocus(win,life.signal)
  const node=name=>({
    isConnected:true,visible:true,
    getClientRects(){return this.visible?[{}]:[]},
    focus({preventScroll}){assert.equal(preventScroll,true);calls.push(name)},
    scrollIntoView({block}){calls.push(block)}
  })
  return {win,life,calls,node,layout,...handoff,observed:()=>observed,
    focus(value){focused=value;win.dispatchEvent(new Event(value?'focus':'blur'))}}
}

test('workspace reveals only the latest connected target after both frame focus and layout',()=>{
  const f=focusFixture(),card=f.node('approval')
  f.reveal(f.node('composer'))
  f.reveal(card,{block:'center'})
  assert.deepEqual(f.calls,[])
  card.visible=false
  f.focus(true)
  assert.equal(f.observed(),card)
  assert.deepEqual(f.calls,[])
  card.visible=true
  f.layout()
  assert.equal(f.observed(),null)
  f.layout()
  f.focus(false)
  f.focus(true)
  assert.deepEqual(f.calls,['approval','center'])
  f.reveal(f.node('next'))
  assert.deepEqual(f.calls,['approval','center','next','nearest'])
})

test('workspace focus never overrides new input, a removed target, suspension or disposal',()=>{
  for(const cause of ['pointerdown','keydown','removed','cancel','abort','blur']){
    const f=focusFixture(),card=f.node('approval')
    card.visible=false
    f.focus(true)
    f.reveal(card)
    assert.equal(f.observed(),card)
    if(cause==='removed')card.isConnected=false
    else if(cause==='cancel')f.cancel()
    else if(cause==='abort'){f.life.abort();f.reveal(card)}
    else if(cause==='blur')f.focus(false)
    else f.win.dispatchEvent(new Event(cause))
    card.visible=true
    f.layout()
    f.focus(true)
    assert.equal(f.observed(),null,cause)
    assert.deepEqual(f.calls,[],cause)
  }
})
