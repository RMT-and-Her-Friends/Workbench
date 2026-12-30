import test from 'node:test'
import assert from 'node:assert/strict'
import {openAssistant} from '../packs/macro/assistance-service.js'

const ops=['advisors','suggest','adoptSuggestion','cancelSuggestion']
const plugin={id:'grant-1',plugin:'independent',title:'本地检查'}
function registry(operations){
  let provider='one'
  const calls=[]
  return {
    calls,replace(){provider='two'},
    async discover(name,version){
      assert.deepEqual([name,version],['macro',1])
      if(!operations)return
      const owner=provider
      return {
        supports:op=>operations.includes(op),
        async call(op,data){
          calls.push({owner,op,data})
          if(provider!==owner)throw Error('provider changed')
          if(op==='advisors')return {plugins:[plugin]}
          if(op==='suggest')return {ticket:'receipt',summary:'已检查',suggestions:[]}
          if(op==='adoptSuggestion')return {accepted:data.selection}
          return null
        }
      }
    }
  }
}

for(const feature of ['edit','organize','repair']){
  test(feature+' checks the complete macro workflow without resolving any AI provider',async()=>{
    await assert.rejects(openAssistant(registry(),feature),/未启用/)
    for(const omit of ops){
      const services=registry(ops.filter(op=>op!==omit))
      await assert.rejects(openAssistant(services,feature),/未提供完整/)
      assert.deepEqual(services.calls,[])
    }
  })
  test(feature+' binds local suggestions, adoption and cancellation to the original provider',async()=>{
    const services=registry(ops)
    const panel=await openAssistant(services,feature)
    assert.equal(panel.capture,undefined)
    assert.deepEqual(panel.settings.plugins,[plugin])
    assert.equal(services.calls[0].data.purpose,feature)
    const context={message:'仅本次'}
    await assert.rejects(panel.execute({id:'invalid',provider:'other',context}),/重新选择/)
    await assert.rejects(panel.execute({id:'hidden',provider:plugin.id,context,frames:[{}]}),/截图/)
    assert.equal(services.calls.length,1)
    const first=await panel.execute({id:'test',provider:plugin.id,context})
    assert.deepEqual(services.calls[1].data,{id:'test',provider:plugin.id,purpose:feature,context})
    assert.deepEqual(await first.adopt(['candidate']),{accepted:['candidate']})
    assert.deepEqual(services.calls.at(-1).data,{id:'test',ticket:'receipt',selection:['candidate']})
    await assert.rejects(first.adopt(['candidate']),/失效/)
    const second=await panel.execute({id:'second',provider:plugin.id,context})
    services.replace()
    await assert.rejects(second.adopt([1]),/provider changed/)
    await assert.rejects(panel.execute({id:'another',provider:plugin.id,context}),/provider changed/)
    await assert.rejects(panel.cancel('test'),/provider changed/)
    assert.ok(services.calls.every(c=>c.owner==='one'))
    await openAssistant(services,feature)
    assert.equal(services.calls.at(-1).owner,'two')
  })
}

test('scene access is optional and locked to the current failure and macro provider',async()=>{
  const services=registry([...ops,'captureSuggestion'])
  const review=await openAssistant(services,'repair')
  const data={runId:'task',failureTicket:'waiting',id:'capture',scope:'window'}
  await review.capture(data)
  assert.deepEqual(services.calls.at(-1),{owner:'one',op:'captureSuggestion',data})
  assert.equal((await openAssistant(services,'edit')).capture,undefined)
})

test('closing before a late preview makes its adoption impossible',async()=>{
  const services=registry(ops)
  const review=await openAssistant(services,'organize')
  const request=review.execute({id:'closed',provider:plugin.id,context:{}})
  await review.cancel('closed')
  await assert.rejects(request,/取消/)
  assert.deepEqual(services.calls.map(c=>c.op),['advisors','suggest','cancelSuggestion'])
})
