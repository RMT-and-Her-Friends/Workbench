import test from 'node:test'
import assert from 'node:assert/strict'
import {openAssistant} from '../../packs/macro/assistance-service.js'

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

const extra=['externalAdvisors','prepareSuggestion','sendSuggestion']
const external={id:'external-1',plugin:'sample',title:'所选连接',images:true,destination:'sample / chosen'}
function online(override={},supported=extra){
  const calls=[]
  const service={
    supports:name=>[...ops,...supported].includes(name),
    async call(name,data,options={}){
      calls.push({name,data,options})
      if(override[name])return override[name](data,options)
      if(name==='advisors')return {plugins:[plugin]}
      if(name==='externalAdvisors')return {plugins:[external]}
      if(name==='prepareSuggestion')return {review:{ticket:'opaque',summary:['本次连接']}}
      if(name==='sendSuggestion')return {ticket:'adoption',summary:'仅预览'}
      if(name==='adoptSuggestion')return data.selection
      if(name==='cancelSuggestion')return null
      throw Error('wrong path')
    }
  }
  return {calls,discover:async()=>service}
}
const data={id:'new',provider:external.id,context:{message:'approved projection'},frames:[{index:1,image:'approved'}]}
test('external assistance requires a complete optional workflow, degradation keeps local choices',async()=>{
  for(const omit of extra){
    const services=online({},extra.filter(k=>k!==omit))
    const api=await openAssistant(services,'edit')
    assert.deepEqual(api.settings.plugins,[plugin])
    assert.deepEqual(services.calls.map(c=>c.name),['advisors'])
  }
  const services=online({externalAdvisors(){throw Error('offline')}})
  const api=await openAssistant(services,'edit')
  assert.deepEqual(api.settings.plugins,[plugin])
  await assert.rejects(api.execute(data),/重新选择/)
  assert.deepEqual(services.calls.map(c=>c.name),['advisors','externalAdvisors'])
})
test('only the opaque ticket is submitted and only a fresh adoption ticket can apply',async()=>{
  const services=online()
  const api=await openAssistant(services,'organize')
  assert.deepEqual(api.settings.plugins,[plugin,external])
  const preview=await api.execute(data)
  assert.deepEqual(services.calls.map(c=>c.name),['advisors','externalAdvisors','prepareSuggestion','sendSuggestion'])
  assert.deepEqual(services.calls[2].data,{...data,purpose:'organize'})
  assert.deepEqual(services.calls[3].data,{ticket:'opaque'})
  assert.deepEqual(await preview.adopt(['first']),['first'])
  assert.deepEqual(services.calls[4].data,{id:'new',ticket:'adoption',selection:['first']})
  await assert.rejects(preview.adopt(['second']),/失效/)
})
test('no fallback or replay after native refusal, no send after closing the dialog',async()=>{
  for(const held of ['prepareSuggestion','sendSuggestion']){
    let entered
    const ready=new Promise(resolve=>entered=resolve)
    const services=online({[held]:(_,opts)=>new Promise((resolve,reject)=>{
      entered()
      opts.signal?.addEventListener('abort',()=>reject(Error('已取消')),{once:true})
    })})
    const api=await openAssistant(services,'organize')
    const pending=api.execute(data)
    await ready
    await api.cancel(data.id)
    await assert.rejects(pending,/取消/)
    assert.deepEqual(services.calls.map(c=>c.name),['advisors','externalAdvisors','prepareSuggestion',
      ...held==='sendSuggestion'?['sendSuggestion']:[],'cancelSuggestion'])
  }
  const services=online({sendSuggestion(){throw Error('declined')}})
  const api=await openAssistant(services,'organize')
  await assert.rejects(api.execute(data),/declined/)
  assert.deepEqual(services.calls.map(c=>c.name),['advisors','externalAdvisors','prepareSuggestion','sendSuggestion','cancelSuggestion'])
})
test('a missing preview or duplicate provider cannot trigger disclosure',async()=>{
  const duplicate=online({externalAdvisors:()=>({plugins:[{...external,id:plugin.id}]})})
  await assert.rejects(openAssistant(duplicate,'edit'),/重复/)
  const missing=online({prepareSuggestion:()=>({review:{}})})
  const api=await openAssistant(missing,'organize')
  await assert.rejects(api.execute(data),/预览/)
  assert.ok(!missing.calls.some(c=>c.name==='sendSuggestion'))
})
