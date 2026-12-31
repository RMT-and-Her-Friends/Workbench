// Independent Node implementations. The only side effect is a marker in
// the test directory so that failed handshakes can prove non-dispatch.
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {writeFile} from 'node:fs/promises'
import path from 'node:path'

export const registrations=['sample','missing','wrong']
export async function installRegistrations(install,tmp){
  const touched=JSON.stringify(path.join(tmp,'unexpected-dispatch'))
  for(const [index,service] of registrations.entries()){
    const name=['example-editor','example-scheduler','example-chat'][index]
    await install('service-provider',name,async({runtimeService:spec},folder)=>{
      const id={type:'object',required:['id'],properties:{id:{type:'string'}}}
      spec.provides={[service]:1}
      spec.contract={contractId:'fixture/v1',requires:['sample.read'],
        events:{change:id},operations:{
          save:{write:true,params:id,result:id},count:{result:{type:'integer'}},bad:{result:id},
          optional:{optional:true},private:{optional:true,requires:['sample.admin']}
        }}
      const source=service==='wrong'?`
        import {createInterface} from 'node:readline'
        import {writeFileSync} from 'node:fs'
        for await(const line of createInterface({input:process.stdin})){
          const request=JSON.parse(line)
          if(request.api)console.log(JSON.stringify({op:'ready',service:'wrong',version:2,api:1}))
          else if(request.method)writeFileSync(${touched},'wrong')
        }
      `:`
        import {serve} from './service.mjs'
        import {writeFileSync} from 'node:fs'
        await serve('${service}',1,ctx=>{
          let calls=0
          ctx.register('save',({id})=>{
            if(ctx.id==='missing')writeFileSync(${touched},'missing')
            calls++
            if(id==='bad')return {id:false}
            return {id}
          })
          ctx.register('bad',()=>({id:123}))
          ctx.register('private',()=>null)
          if(ctx.id==='sample')ctx.register('count',()=>{
            ctx.emit('change',{id:9})
            ctx.emit('change',{id:'ok'})
            return calls
          })
        })
      `
      await writeFile(path.join(folder,'server.mjs'),source)
    })
  }
}

export async function checkRegistrations({rpc,ui,stamp,tmp}){
  const consumer={caller:'example-client',stamp}
  const invoke=(service,operation='save',params={id:'ok'})=>rpc('services.call',{...consumer,service,version:1,operation,params})
  const entry=(list,id)=>list.find(v=>v.name===id)
  const list=await rpc('services.list',consumer)
  const sample=entry(list,'sample')
  assert.equal(sample.registration,'declared')
  assert.equal(sample.online,false)
  assert.equal(entry(list,'echo').registration,'legacy')
  for(const [id,why] of [['missing',/missing\.count/],['wrong',/主版本 v1/]]){
    const failure=await invoke(id)
    assert.equal(failure.failure,'notDispatched',JSON.stringify(failure))
    assert.match(failure.detail,why)
  }
  assert.equal(existsSync(path.join(tmp,'unexpected-dispatch')),false)
  const verified=entry(await rpc('services.list',{...consumer,verify:{service:'sample',stamp:sample.stamp}}),'sample')
  assert.equal(verified.registration,'verified')
  assert.deepEqual(verified.operations.toSorted(),['bad','count','save'])
  assert.equal((await invoke('sample','optional')).failure,'notDispatched')
  assert.equal((await invoke('sample','private')).failure,'notDispatched')
  assert.equal((await invoke('sample','save',{id:9})).failure,'notDispatched')
  assert.equal((await invoke('sample','bad')).failure,'serviceProtocol')
  await ui(`import('./protocol.js').then(m=>{
    window.sampleEvents=[]
    m.runtimeEvents.addEventListener('services.event.sample.change',e=>window.sampleEvents.push(e.detail))
    return true
  })`)
  assert.equal(await invoke('sample','count'),0)
  assert.deepEqual(await ui('window.sampleEvents'),[{id:'ok'}])
  assert.equal((await invoke('sample','save',{id:'bad'})).failure,'writeUnknown')
  assert.equal(await invoke('sample','count'),1)
  assert.deepEqual(await invoke('sample'),{id:'ok'})
  console.log('PASS runtime table and major version checked before writing, optional and unauthorized methods withheld, bad payloads and events contained, unknown write never repeated')
}
