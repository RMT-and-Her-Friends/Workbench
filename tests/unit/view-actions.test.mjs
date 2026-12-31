import {test} from 'node:test'
import assert from 'node:assert/strict'
import {viewActions} from '../../packs/workbench/views/view-actions.js'

const view={plugin:'demo',stamp:'v1',id:'page'}
const input={block:2,definition:'full',args:{value:'draft'}}
function setup(ask,overrides={}){
  const calls=[],stop={}
  async function send(method,params){
    calls.push([method,params])
    if(overrides[method])return overrides[method]()
    if(method==='views.prepare')return {ticket:'a',args:{value:'frozen'}}
    if(method==='views.run')return {value:'result'}
  }
  return {...viewActions(view,stop,send,ask),stop,calls}
}

test('ordinary manual views use a host ticket without a second confirmation',async()=>{
  const job=setup(()=>assert.fail('unexpected prompt'),{'views.prepare':()=>({ticket:'b',confirm:false})})
  assert.equal(await job.execute(input),'result')
  assert.deepEqual(job.calls.map(([method])=>method),['views.prepare','views.run'])
  assert.deepEqual(job.calls[1][1],{ticket:'b'})
})

test('only the ticket is executed after the user reviews the host snapshot',async()=>{
  const job=setup(info=>{
    assert.deepEqual(info.args,{value:'frozen'})
    assert.equal(job.calls.length,1)
    return true
  })
  assert.equal(await job.execute(input),'result')
  assert.deepEqual(job.calls,[
    ['views.prepare',{...input,plugin:'demo',stamp:'v1',view:'page'}],
    ['views.run',{ticket:'a',confirmed:true}]
  ])
  assert.ok(job.stop.hidden)
})

test('denial and unmount during prepare or confirmation dispose the ticket without a run',async()=>{
  for(const when of ['deny','prepare','prompt']){
    const job=setup(()=>{
      assert.notEqual(when,'prepare')
      if(when==='prompt')job.abort()
      return false
    })
    const result=job.execute(input)
    if(when==='prepare')job.abort()
    await assert.rejects(result,/取消/)
    assert.deepEqual(job.calls.map(([method])=>method),['views.prepare','views.cancel'])
    assert.equal(job.calls[1][1].ticket,'a')
  }
})

test('double submission is blocked and stopping a running view discards late replies',async()=>{
  let finish,started
  const running=new Promise(resolve=>{started=resolve})
  const job=setup(()=>true,{'views.run':()=>new Promise(resolve=>{finish=resolve;started()})})
  const result=job.execute(input)
  await running
  await assert.rejects(job.execute(input),/当前调用/)
  job.stop.onclick()
  job.abort()
  finish({value:'late'})
  await assert.rejects(result,/取消/)
  assert.deepEqual(job.calls.map(([method])=>method),['views.prepare','views.run','views.cancel'])
  assert.ok(job.stop.hidden)
})

test('an unknown result never retries the call and warns about possible side effects',async()=>{
  const job=setup(()=>true,{'views.run':()=>{throw {code:'writeUnknown'}}})
  await assert.rejects(job.execute(input),/避免重复执行/)
  assert.deepEqual(job.calls.map(([method])=>method),['views.prepare','views.run','views.cancel'])
})
