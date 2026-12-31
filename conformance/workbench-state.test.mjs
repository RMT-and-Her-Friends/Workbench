import test from 'node:test'
import {readFileSync} from 'node:fs'
import {setImmediate as tick} from 'node:timers/promises'
import assert from 'node:assert/strict'
import {catalogOrder,legacyWorkspaceValues,executionChoices,privateDataManagement} from '../sdk/platform/workbench-state.js'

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
