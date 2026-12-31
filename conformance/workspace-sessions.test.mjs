import assert from 'node:assert/strict'
import test from 'node:test'
import {macroRuns,runControls,resolveLaunch} from '../packs/macro/runs.js'
import {generations} from '../packs/chat/generations.js'

test('macro outcomes keep pending effects and ignored failures separate from clean success',()=>{
  for(const [outcome,error,stopped,expected] of [
    [{unresolvedEffects:1,ignoredFailures:2},null,false,'unresolved'],
    [{unresolvedEffects:0,ignoredFailures:2},null,false,'ignored'],
    [{unresolvedEffects:1},'failed',false,'error'],
    [{unresolvedEffects:1},null,true,'stopped'],
    [undefined,null,false,'success']
  ]){
    const runs=macroRuns(),job=runs.register({id:'run',item:{}})
    runs.settle(job,error,stopped,outcome)
    assert.equal(job.state,expected)
  }
})
const noop=()=>{}
const owner=()=>({id:'one',kind:'macro',name:'Example'})

test('restoration distinguishes a live editor, a different revision and a second instance with the same owner',async()=>{
  const runs=macroRuns(),item=owner()
  const start={id:'first',macroId:item.id,revision:3}
  assert.equal(runs.canAttach(start,item,4),false)
  const prior=runs.background(start)
  assert.equal(runs.editor('first'),undefined)
  assert.equal(runs.hasUnbound(item),true)
  assert.equal(runs.canAttach({...start,id:'second',revision:4},item,4),true)
  const editor=runs.register({id:'second',item})
  const next={...start,id:'third',revision:4}
  assert.equal(runs.canAttach(next,item,4),false)
  const third=runs.background(next)
  assert.equal(runs.background(next),undefined)
  assert.equal(runs.attached().length,1)
  assert.equal(runs.settle(prior,null,false),true)
  assert.equal(runs.settle(prior,'late'),false)
  await prior.done
  assert.equal(prior.state,'success')
  assert.equal(runs.active(item),editor)
  assert.equal(runs.settle(third,null,true),true)
  assert.equal(runs.hasUnbound(item),false)
  assert.equal(runs.forget(item),false)
  assert.equal(runs.settle(editor,'failed'),true)
  assert.equal(runs.record(item).state,'error')
  assert.equal(runs.forget(item),true)
  assert.equal(runs.busy,false)
})

test('a picker temporarily owns the editor without replacing its repair job or record',async()=>{
  const runs=macroRuns(),item=owner()
  const job=runs.register({id:'job',item,debug:true})
  const pick=runs.register({id:'pick',item,pick:{}})
  assert.equal(runs.record(item),job)
  assert.equal(runs.active(item),pick)
  assert.throws(()=>runs.register({id:'repeat',item,pick:{}}))
  pick.options=['one']
  runs.settle(pick)
  assert.deepEqual(await pick.done,['one'])
  assert.equal(runs.active(item),job)
  assert.equal(runs.updatePause({id:'job',revision:1,state:'paused'}),undefined)
  job.events.set(1,{step:{state:'queued'}})
  job.events.set(2,{step:{state:'success'}})
  runs.settle(job,null,true)
  assert.equal(job.events.get(1).step.state,'stopped')
  assert.equal(job.events.get(2).step.state,'success')
})

test('only the current run can process a pause, release a pending stop or surface a failure',async()=>{
  const runs=macroRuns(), item=owner()
  const old=runs.register({id:'job',item})
  old.started=true
  old.approval={ticket:'one'}
  old.deciding=true
  const pause=runs.updatePause({id:'job',revision:2,state:'paused'})
  assert.equal(pause.approval,null)
  assert.equal(pause.deciding,false)
  runs.updatePause({id:'job',revision:1,state:'running'})
  assert.equal(old.pauseState,'paused')
  const replies=[]
  const controls=runControls(runs,{changed:noop,warn:assert.fail,request:()=>{
    const answer=Promise.withResolvers()
    replies.push(answer)
    return answer.promise
  }})
  const waiting=[controls.pause(old,false),controls.stop(old),controls.stop(old)]
  assert.equal(replies.length,2)
  runs.settle(old,null,true)
  const current=runs.register({id:old.id,item})
  current.stopping=true
  for(const reply of replies)reply.reject(Error('stale'))
  await Promise.all(waiting)
  assert.equal(current.stopping,true)
  assert.equal(runs.active(item),current)
})

test('an unknown macro launch is checked without replay and a terminal event outranks an outstanding probe',async()=>{
  for(const result of ['success','race']){
    const runs=macroRuns(),item=owner(),job=runs.register({id:'one',item})
    let count=0
    await resolveLaunch(job,{current:runs.current,signal:new AbortController().signal,changed:noop,wait:noop,
      lookup:async id=>{
        assert.equal(id,job.id)
        count++
        if(count===1)throw Error('interrupted')
        if(count===2)return {state:'checking'}
        if(result==='race')runs.settle(job,null,true)
        return {state:'success'}
      },
      complete:(...args)=>assert.equal(runs.settle(...args),true)})
    assert.equal(count,3)
    assert.equal(job.state,result==='success'?'success':'stopped')
    assert.equal(runs.busy,false)
  }
})

function streams(override={}) {
  return generations({request:assert.fail,notify:noop,deleting:new Set(),selectedPlugins:names=>new Set(names),
    writer:{refresh:async()=>true},view:{},...override})
}
const stream=id=>({id,kind:'ask',base:'original',tools:['one'],model:'old',
  chat:{id:'chat-'+id,messages:[{role:'assistant',status:'streaming',content:''}]},
  steps:[],round:1,text:'partial'})

test('rehydration restores the actual recipient, transient approval and independent generation ids',async()=>{
  const live=streams(),a=stream('a'),b=stream('b')
  const chat={id:a.chat.id},other={id:b.chat.id}
  a.approval={ticket:'never persist',step:{seq:1,state:'approval',name:'one',round:1}}
  const job=live.restore(chat,a)
  live.restore(other,b)
  assert.equal(live.restore(chat,b),undefined)
  assert.equal(job.approval.ticket,a.approval.ticket)
  assert.equal(job.base,'original')
  assert.equal(job.plugins.has('one'),true)
  assert.ok(!JSON.stringify(chat).includes(a.approval.ticket))
  live.delta({id:'b',text:' other'})
  live.interrupted('a')
  live.delta({id:'a',text:' stale'})
  assert.equal(job.approval,null)
  assert.equal(job.reply.steps[0].state,'stopped')
  assert.equal(job.reply.content,'partial')
  assert.equal(live.jobs.get(other).reply.content,'partial other')
  await job.publishing
  assert.equal(live.jobs.size,1)
})

test('a terminal summary accepts neither late deltas nor a second terminal event while saving',async()=>{
  const wait=Promise.withResolvers()
  let publications=0,finished=0
  const live=streams({writer:{refresh:async chat=>{
    publications++
    await wait.promise
    chat.messages=[{content:'partial',interrupted:{content:'old'}}]
    return true
  }},view:{finished:()=>finished++}})
  const data=stream('one'), chat={id:data.chat.id}
  data.kind='summary'
  data.chat.messages[0]={role:'assistant',status:'error',content:'old',steps:[{seq:1,state:'success'}]}
  data.done={stopped:false}
  const job=live.restore(chat,data)
  assert.equal(chat.messages.at(-1).content,'old')
  assert.equal(live.stop(chat),job.publishing)
  live.delta({id:data.id,text:' late'})
  live.tool({id:data.id,ticket:'late',step:{seq:2,state:'approval'}})
  live.interrupted(data.id)
  assert.equal(job.approval,null)
  wait.resolve()
  await job.publishing
  assert.equal(publications,1)
  assert.equal(finished,1)
  assert.equal(live.jobs.size,0)
  assert.equal(chat.messages.at(-1).content,'partial')
  assert.equal(chat.messages.at(-1).interrupted.content,'old')
})

import {macroFeatures} from '../packs/macro/features.js'

test('desktop availability and registered methods gate each optional action independently',()=>{
  const all={supports:()=>true}
  const none=macroFeatures(all,{desktop:[]})
  assert.equal(none.recording,false)
  assert.equal(none.targets,false)
  assert.equal(none.filePicker,false)
  assert.equal(none.capture,false)
  assert.equal(none.debug,true)
  assert.equal(none.versions,true)
  const subset=macroFeatures(all,{desktop:['window.automation','file.dialog']})
  assert.equal(subset.targets,true)
  assert.equal(subset.recording,false)
  assert.equal(subset.controlPicker,true)
  assert.equal(subset.filePicker,true)
  const missing=macroFeatures({supports:op=>op!=='record'},{desktop:['input.recording','window.automation','screen.capture']})
  assert.equal(missing.capture,true)
  assert.equal(missing.recording,false)
  assert.equal(missing.windowPicker,true)
  assert.equal(macroFeatures(all,{desktop:['input.recording','window.automation']}).recording,true)
})
