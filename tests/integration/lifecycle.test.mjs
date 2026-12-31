import test from 'node:test'
import assert from 'node:assert/strict'
import {createLifecycle} from '../../sdk/platform/lifecycle.js'
import {createWorkbench} from '../../sdk/platform/workbench-sdk.js'

const provider={name:'backend',stamp:'a',enabled:true,frontend:true,runtimeService:{provides:{test:1}}}
const reader={name:'reader',stamp:'b',enabled:true,frontend:true}
const extra={name:'optional',stamp:'c',enabled:true,frontend:true}
const initial=[provider,reader,extra]
test('a workspace with only prepareDisable can veto exit in either shell',async()=>{
  const lifecycle=createLifecycle(new Map([['editor',{prepareDisable:async()=>false}]]))
  let warned=false
  assert.equal(await lifecycle.close({post:()=>{},exit:assert.fail,unsaved:()=>{warned=true}}),false)
  assert.ok(warned)
})
function harness(){
  const trace=[], workspaces=new Map(), errors=[]
  const lifecycle=createLifecycle(workspaces,{freeze(){trace.push('freeze');return ()=>trace.push('restore')}})
  let enabled=true,dirty=false,stamp=provider.stamp
  const contexts=new Map(),calls=[]
  const sdk=createWorkbench({
    load:async name=>({manifest:{permissions:[],requiresServices:name==='reader'?{test:1}:{},uses:name==='optional'?{test:1}:{}}}),
    report:e=>errors.push(e.message),
    platform:{lifecycle,context:()=>({}),serviceCatalog:async()=>enabled?[{name:'test',version:1,stamp}]:[],
      callService:args=>calls.push(args.expectedProvider),
      isolate:async ctx=>{
        contexts.set(ctx.id,ctx)
        trace.push('activate '+ctx.id)
        workspaces.set(ctx.id,{
          prepareDisable:()=>{trace.push('prepare '+ctx.id);if(dirty&&ctx.id==='reader')throw Error('not saved')},
          saved:()=>{trace.push('saved '+ctx.id);return true}
        })
        ctx.onDispose(()=>{trace.push('dispose '+ctx.id);workspaces.delete(ctx.id)})
      }}
  })
  const disable=async(fail=false)=>sdk.change({...provider,enabled:false},async()=>{
    trace.push('host')
    if(fail)throw Error('busy')
    enabled=false
    sdk.sync([reader,extra])
  })
  return {sdk,trace,disable,errors,workspaces,contexts,calls,replace:v=>stamp=v,dirty:v=>dirty=v,online:v=>enabled=v}
}

test('disabling a provider preflights hard dependents before the provider, vetoes safely and releases exactly once',async()=>{
  const h=harness()
  await h.sdk.sync(initial)
  h.dirty(true)
  h.trace.length=0
  await assert.rejects(h.disable(),/not saved/)
  assert.deepEqual(h.trace,['freeze','prepare reader','restore'])
  h.dirty(false)
  await assert.rejects(h.disable(true),/busy/)
  assert.equal(h.workspaces.size,3)
  h.trace.length=0
  await h.disable()
  await h.sdk.ready()
  assert.deepEqual(h.trace,['freeze','prepare reader','prepare backend','saved reader','saved backend','host','dispose reader','dispose backend','restore'])
  assert.deepEqual([...h.workspaces.keys()],['optional'])
  h.online(true)
  await h.sdk.sync(initial)
  assert.equal(h.workspaces.size,3)
  h.sdk.dispose()
})

test('an unexpected dependency outage preserves a dirty workspace without retaining the removed provider',async()=>{
  const h=harness()
  await h.sdk.sync(initial)
  h.dirty(true);h.online(false)
  await h.sdk.sync([reader,extra])
  assert.deepEqual([...h.workspaces.keys()].sort(),['optional','reader'])
  assert.match(h.errors[0],/保留工作区/)
  h.online(true)
  await h.sdk.sync(initial)
  assert.equal(h.trace.filter(t=>t==='activate reader').length,1)
  h.sdk.dispose()
})

test('a changing catalog or a late unsaved flag cannot commit a stale disable',async()=>{
  const h=harness()
  await h.sdk.sync(initial)
  h.workspaces.get('reader').saved=()=>false
  await assert.rejects(h.disable(),/未保存/)
  await assert.rejects(h.sdk.change({...provider,stamp:'old',enabled:false},assert.fail),/变化/)
  assert.ok(!h.trace.includes('host'))
  h.sdk.dispose()
})

test('both shells share exit guards, stop, flush, final verification and resume on failure',async()=>{
  const trace=[],w={guardExit:()=>true,stop:()=>trace.push('stop'),flush:()=>trace.push('flush'),saved:()=>false,
    resume:()=>trace.push('resume'),failure:()=>'dirty'}
  const lifecycle=createLifecycle(new Map([['editor',w]]),{freeze:()=>()=>trace.push('restore')})
  const close=()=>lifecycle.close({post:m=>trace.push(m),exit:()=>trace.push('exit'),unsaved:msg=>trace.push(msg)})
  assert.equal(await close(),false)
  assert.deepEqual(trace.splice(0),['close:prompt'])
  w.guardExit=()=>false
  assert.equal(await close(),false)
  assert.deepEqual(trace.splice(0),['close:pending','stop','flush','restore','resume','close:prompt','dirty'])
  w.saved=()=>true
  const [a,b]=await Promise.all([close(),close()])
  assert.equal(a,true)
  assert.equal(b,false)
  assert.equal(trace.filter(t=>t==='exit').length,1)
  assert.equal(lifecycle.closing,true)
})

test('same-version replacements cannot receive a saved draft before the dependent reactivates',async()=>{
  const h=harness()
  await h.sdk.sync(initial)
  const prior=h.contexts.get('reader')
  const updated=[{...provider,stamp:'next'},reader,extra]
  h.dirty(true)
  h.replace('next')
  await h.sdk.sync(updated)
  assert.equal(prior.signal.aborted,false)
  assert.equal(await prior.services.discover('test',1),undefined)
  await prior.services.call('test',1,'save',{})
  assert.deepEqual(h.calls,['a'])
  h.dirty(false)
  await h.sdk.sync(updated)
  assert.equal(prior.signal.aborted,true)
  await h.contexts.get('reader').services.call('test',1,'save',{})
  assert.deepEqual(h.calls,['a','next'])
  assert.equal(h.trace.filter(t=>t==='activate optional').length,1)
  assert.equal(h.trace.filter(t=>t==='activate reader').length,2)
  h.sdk.dispose()
})

test('removal and same-name replacement preflight the workspace and quarantine an unsaved caller',async()=>{
  const h=harness()
  await h.sdk.sync(initial)
  const old=h.contexts.get('reader'),states=[]
  old.onAvailability(value=>states.push(value))
  h.dirty(true)
  await h.sdk.sync([provider,extra])
  assert.ok(h.workspaces.has('reader'))
  assert.equal(old.signal.aborted,false)
  assert.equal(old.available(),false)
  assert.deepEqual(states,[true])
  assert.throws(()=>old.services.call('test',1,'save',{}),/停用/)
  assert.deepEqual(h.calls,[])
  await h.sdk.sync(initial)
  assert.equal(old.available(),true)
  assert.equal(h.contexts.get('reader'),old)
  assert.deepEqual(states,[true,false])
  const newer=[provider,{...reader,stamp:'new'},extra]
  await h.sdk.sync(newer)
  assert.equal(h.contexts.get('reader'),old)
  assert.equal(old.available(),false)
  h.dirty(false)
  await h.sdk.sync(newer)
  assert.notEqual(h.contexts.get('reader'),old)
  assert.equal(old.signal.aborted,true)
  assert.equal(h.trace.filter(t=>t==='dispose reader').length,1)
  assert.equal(h.trace.filter(t=>t==='activate reader').length,2)
  h.sdk.dispose()
})

test('a false final saved flag also vetoes catalog removal',async()=>{
  const h=harness()
  await h.sdk.sync(initial)
  h.workspaces.get('reader').saved=()=>false
  await h.sdk.sync([provider,extra])
  assert.ok(h.workspaces.has('reader'))
  assert.match(h.errors.at(-1),/未保存/)
  h.workspaces.get('reader').saved=()=>true
  await h.sdk.sync([provider,extra])
  assert.ok(!h.workspaces.has('reader'))
  h.sdk.dispose()
})
