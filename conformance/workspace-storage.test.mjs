import test from 'node:test'
import assert from 'node:assert/strict'
import * as bridge from '../sdk/platform/workbench-state.js'

test('workspace writes are serialized across permissions and the host revision advances only on acknowledgement',async()=>{
  const first=Promise.withResolvers(),calls=[]
  const db=bridge.workspaceStores({revision:'r0',storage:[['draft',1]],configuration:[]},()=>{},change=>{
    calls.push(change)
    return calls.length===1?first.promise:{revision:'r2'}
  })
  const save=db.storage.set('draft',2),setting=db.configuration.set('name','a')
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(calls.length,1)
  assert.equal(db.storage.get('draft'),1)
  first.resolve({revision:'r1'})
  await Promise.all([save,setting])
  assert.deepEqual(calls,[
    {op:'set',kind:'storage',key:'draft',value:2,expected:'r0'},
    {op:'set',kind:'configuration',key:'name',value:'a',expected:'r1'}
  ])
  assert.deepEqual(db.storage.entries(),[['draft',2]])
})

test('a rejected save cannot advance the snapshot or skip a new access check',async()=>{
  let enabled=true
  const calls=[]
  const db=bridge.workspaceStores({revision:'r0',storage:[['old',true]]},kind=>{
    if(kind!=='storage'||!enabled)throw Error('disabled')
  },async change=>{
    calls.push(change)
    if(calls.length===1)throw Error('disk')
    return {revision:'r1'}
  })
  await assert.rejects(db.storage.delete('old'),/disk/)
  assert.equal(db.storage.get('old'),true)
  assert.throws(()=>db.configuration.entries(),/disabled/)
  await db.storage.delete('old')
  assert.equal(calls.at(-1).expected,'r0')
  assert.equal(db.storage.get('old'),null)
  const stale=db.storage.set('new',true)
  enabled=false
  await assert.rejects(stale,/disabled/)
  assert.equal(calls.length,2)
})

test('legacy browser data is a read-only proposal, namespaced by the exact plugin and restricted to declared categories',()=>{
  const db={'workbench.plugin.4:note.storage.draft':'"text"','workbench.plugin.4:note.configuration.font':'12',
    'workbench.plugin.4:note.storage.__proto__':'false','workbench.plugin.6:note.a.storage.draft':'"wrong"',
    'workbench.plugin.4:note.storage.broken':'{','private':'secret',
    getItem(key){return this[key]??null}, setItem:assert.fail,removeItem:assert.fail}
  const before=Object.entries(db)
  const snapshot=bridge.legacyWorkspaceValues(db,'note',['storage'])
  assert.deepEqual(snapshot,{storage:[['__proto__',false],['draft','text']],configuration:[],unreadable:1})
  assert.deepEqual(Object.entries(db),before)
})

test('独立键写入携带该键上次确认的值，不受另一键回执影响',async()=>{
  const calls=[]
  const db=bridge.workspaceStores({revision:'r0',entryScope:'资料一',storage:[['a','甲']]},()=>{},async change=>{
    calls.push(change)
    return {revision:'r'+calls.length}
  })
  await db.storage.set('b','乙')
  await db.storage.set('a','更新')
  await db.storage.delete('a')
  assert.deepEqual(calls.map(c=>c.entry.before),[[],['甲'],['更新']])
  assert.ok(calls.every(c=>c.entry.scope==='资料一'))
})
