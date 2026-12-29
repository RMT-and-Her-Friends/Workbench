import test from 'node:test'
import assert from 'node:assert/strict'
import {openAssistant} from '../packs/macro/assistance-service.js'

const workflows={
  edit:['macroEditor','editMacro','cancelEditMacro'],
  organize:['organizers','organize','cancelOrganize'],
  repair:['repairers','repair','cancelRepair']
}

function registry(operations){
  let provider='one'
  const calls=[]
  return {
    calls,replace(){provider='two'},
    async discover(name,version){
      assert.deepEqual([name,version],['ai',1])
      if(!operations)return
      const owner=provider
      return {
        supports:op=>operations.includes(op),
        async call(op,data){
          calls.push({owner,op,data})
          if(provider!==owner)throw Error('provider changed')
          return {plugins:[],model:'example',base:'local'}
        }
      }
    }
  }
}

for(const [feature,ops] of Object.entries(workflows)){
  test(feature+' checks the complete workflow before querying the provider',async()=>{
    await assert.rejects(openAssistant(registry(),feature),/未启用/)
    for(const omit of ops){
      const services=registry(ops.filter(op=>op!==omit))
      await assert.rejects(openAssistant(services,feature),/未提供完整/)
      assert.deepEqual(services.calls,[])
    }
  })

  test(feature+' never redirects execution or cancellation to a replacement',async()=>{
    const services=registry(ops)
    const panel=await openAssistant(services,feature)
    assert.equal(panel.capture,undefined)
    await panel.execute({id:'test'})
    assert.deepEqual(services.calls[1].data,{id:'test',base:'local',model:'example'})
    services.replace()
    await assert.rejects(panel.execute({id:'another'}),/provider changed/)
    await assert.rejects(panel.cancel('test'),/provider changed/)
    assert.deepEqual(services.calls.map(c=>c.owner),['one','one','one','one'])
    assert.deepEqual(services.calls.map(c=>c.op),[ops[0],ops[1],ops[1],ops[2]])
    assert.equal((await openAssistant(services,feature)).settings.model,'example')
    assert.equal(services.calls.at(-1).owner,'two')
  })
}

test('repair scene access is optional and stays on the same provider',async()=>{
  const services=registry([...workflows.repair,'repairScene'])
  const review=await openAssistant(services,'repair')
  await review.capture({runId:'task',id:'capture'})
  assert.deepEqual(services.calls.at(-1),{owner:'one',op:'repairScene',data:{runId:'task',id:'capture'}})
})
