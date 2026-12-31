import test from 'node:test'
import assert from 'node:assert/strict'
import {catalogOrder,retainedWorkspaceData,executionChoices,privateDataManagement} from '../../sdk/platform/workbench-state.js'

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
test('catalog revision wins over both late startup and plugin replies',()=>{
  const accept = catalogOrder()
  assert.ok(accept(3))
  for (const earlier of [3,1,2,undefined]) assert.ok(!accept(earlier))
  assert.ok(accept(4))
})

test('只向宿主查询其他安装的资料，迁入回执丢失时按原操作核对',async()=>{
  const target={name:'notes',stamp:'a'.repeat(64)}
  const offer={source:'b'.repeat(64),writer:'c'.repeat(64),fingerprint:'d'.repeat(64),
    destination:'e'.repeat(64),storage:2,configuration:1,operation:'f'.repeat(64)}
  const receipt={operation:offer.operation,storage:2,configuration:1}
  const calls=[]
  const {offers,unavailable}=await retainedWorkspaceData(async(method,params)=>{
    calls.push([method,params])
    if(method==='plugins.storage.sources')return {offers:[offer],unavailable:1}
    if(method==='plugins.storage.transfer')throw Object.assign(Error('回执丢失'),{code:'writeUnknown'})
    if(method==='plugins.storage.receipt')return receipt
    assert.fail(method)
  },{...target,enabled:false})
  assert.equal(unavailable,1)
  assert.equal(offers[0].source,offer.source)
  assert.deepEqual(calls,[['plugins.storage.sources',target]])
  assert.deepEqual(await offers[0].apply(),receipt)
  assert.deepEqual(calls.slice(1),[
    ['plugins.storage.transfer',{...target,offer}],
    ['plugins.storage.receipt',{...target,operation:offer.operation}]
  ])
})
