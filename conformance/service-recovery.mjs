// Isolation fixture. Only a private Node provider and its own sleeping helper
// are interrupted. No keyboard, device, network or workbench data is touched.
import assert from 'node:assert/strict'
import {writeFile} from 'node:fs/promises'
import path from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'

export async function installStalled(install,tmp){
  const control=path.join(tmp,'recovery-mode')
  const mode=value=>writeFile(control,value)
  await mode('ok')
  await install('service-provider','example-observer',async({runtimeService:spec},folder)=>{
    spec.provides={stall:1}
    spec.background=true
    spec.taskSource='stall'
    spec.contract={requires:['stall.read'],quiesce:true,resume:true,
      operations:{info:{},slow:{write:true},hang:{write:true}}}
    await writeFile(path.join(folder,'server.mjs'),`
      import {serve} from './service.mjs'
      import {spawn} from 'node:child_process'
      import {readFileSync} from 'node:fs'
      import {setTimeout as delay} from 'node:timers/promises'
      const mode=readFileSync(${JSON.stringify(control)},'utf8')
      if(mode==='exit')process.exit(12)
      await serve('stall',1,ctx=>{
        let started=0,resumed=0,executed=0
        let helper
        ctx.on('background',()=>{started++})
        ctx.on('resume',()=>{
          if(mode==='reject')throw Error('fixture refuses recovery')
          resumed++
        })
        ctx.on('quiesce',()=>true)
        ctx.register('info',()=>{
          if(!helper){
            helper=spawn(process.execPath,['-e','setTimeout(()=>{},90000)'],{windowsHide:true,stdio:'ignore'})
            helper.unref()
          }
          return {pid:process.pid,helper:helper.pid,started,resumed,executed}
        })
        ctx.register('slow',async()=>{
          // The handler ignores cancellation. It still answers heartbeat
          // frames while it is busy and must not be forcibly restarted.
          await delay(4200)
          return ++executed
        })
        ctx.register('hang',async({id})=>{
          executed++
          ctx.tasks.start({id,name:'无响应测试',stop(){}})
          process.stderr.write(('SyntaxError: example-private-ticket\\nENOENT api-key=private-key\\n').repeat(16000))
          await delay(60)
          Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,45000)
        })
      })
    `)
  })
  return mode
}

async function until(read,predicate,label,ms=12000){
  const deadline=Date.now()+ms
  let result
  do{
    result=await read()
    if(predicate(result))return result
    await delay(80)
  }while(Date.now()<deadline)
  throw Error(label+' '+JSON.stringify(result))
}

const gone=pid=>{
  assert.ok(Number.isSafeInteger(pid)&&pid>0)
  assert.throws(()=>process.kill(pid,0),{code:'ESRCH'})
}
export async function exerciseRecovery({app,ui,rpc,args,slow,counts,mode}){
  const get=async name=>(await rpc('services.list')).find(s=>s.name===name)
  const inspect=()=>get('stall')
  const call=(operation,params={},timeout=8000)=>rpc('services.call',{...args,service:'stall',operation,params,timeout})
  const recover=({name:service,stamp,health:{instance}},action,ticket)=>
    rpc('services.recover',{service,stamp,instance,action,ticket})
  const lookup=(source,id)=>rpc('tasks.lookup',{id,source})
  const ready=entry=>entry?.health.status==='available'&&!entry.health.recovery
  const first=await until(inspect,ready,'initial connection')
  assert.equal(first.background,'ready')
  const consumer=await rpc('services.list',{caller:args.caller,stamp:args.stamp})
  assert.equal(consumer.find(s=>s.name==='stall').health,undefined)
  const initial=await call('info')
  assert.equal(initial.started,1)
  assert.equal((await call('slow',{operationId:'delay'},300)).failure,'writeUnknown')
  assert.match((await recover(first,'prepare')).detail,/仍在处理/)
  await delay(3000)
  const responsive=await inspect()
  assert.ok(ready(responsive))
  assert.equal(responsive.health.instance,first.health.instance)
  assert.equal(responsive.health.unknownWrites,1)
  assert.equal((await until(()=>call('info'),s=>s.executed===1,'slow completion')).pid,initial.pid)
  console.log('PASS one slow write ignores cancellation, stays responsive and completes once in the same process')

  const guard=await get('guard')
  for(const action of ['cancel','deny']){
    const check=await recover(guard,'prepare')
    assert.equal(check.force,false,JSON.stringify(check))
    assert.equal((await counts()).failure,'notDispatched')
    if(action==='cancel')assert.equal((await recover(guard,'cancel',check.ticket)).state,'cancelled')
    else{
      app.denyNextReview('recovery')
      assert.match((await recover(guard,'confirm',check.ticket)).detail,/取消/)
    }
    await until(counts,c=>c.reserved===c.released&&c.reserved>1,'released reservation')
  }
  assert.deepEqual(await counts(),{reserved:3,released:3})
  console.log('PASS explicit cancellation and native denial release the original reservation immediately')

  for(let turn=1;turn<=2;turn++){
    const sample=await call('info')
    const before=await inspect()
    const id='stalled-'+turn
    assert.equal((await call('hang',{id,operationId:id},850)).failure,'writeUnknown')
    await until(()=>lookup('stall',id),t=>t?.state==='running','stalled task reported')
    const frozen=await until(inspect,s=>s.health.status==='unresponsive','detect sustained stall')
    assert.equal(frozen.health.runs,1)
    assert.equal(frozen.health.instance,before.health.instance)
    assert.equal(frozen.health.unknownWrites,turn+1)
    assert.ok(frozen.health.diagnostics.length&&frozen.health.diagnostics.length<=8)
    assert.doesNotMatch(JSON.stringify(frozen),/private-key|private-ticket/)
    assert.equal((await call('hang',{id:'forbidden-replay'})).failure,'notDispatched')
    const check=await recover(frozen,'prepare')
    assert.equal(check.force,true,JSON.stringify(check))
    assert.equal(await slow('record'),turn)
    const other='independent-'+turn
    assert.equal(await rpc('services.call',{...args,service:'guard',operation:'run',params:{id:other}}),other)
    const admitted=await until(()=>lookup('guard',other),s=>s?.state==='running','unrelated task started')
    assert.ok(admitted.taskId&&admitted.taskId!==other)
    await rpc('tasks.control',{source:'guard',id:admitted.taskId,action:'stop'})
    await until(()=>lookup('guard',other),s=>s?.state==='stopped','unrelated task stopped')
    if(turn===1){
      assert.equal((await recover(frozen,'cancel',check.ticket)).state,'cancelled')
      const row='[data-plugin="example-observer"]'
      const click=async selector=>{
        const expression='document.querySelector('+JSON.stringify(selector)+')'
        await app.main.wait(expression+'?.getClientRects().length&&!'+expression+'.closest("[inert]")')
        await ui(expression+'.click();true')
      }
      await click('[data-role=updates]')
      await click(row+' [data-role=updates-recover]')
      await app.main.wait('document.querySelector(".updates-body")?.textContent.includes("原进程组")')
      const affected=await ui('document.querySelector("[data-role=recovery-impact]")?.textContent')
      assert.ok(affected?.includes('无响应测试')&&affected.includes('stall v1'),affected)
      const active=(await rpc('tasks.snapshot')).active.find(t=>t.source==='stall'&&t.runId===id)
      assert.ok(active&&affected.includes(active.id),affected)
      await click('[data-role=updates-confirm]')
      await click('[data-role=updates-close]')
    }else{
      assert.equal((await recover(frozen,'confirm',check.ticket)).state,'recovering')
    }
    const next=await until(inspect,s=>ready(s)&&s.health.instance!==before.health.instance,'successor')
    const approval=app.reviews.findLast(r=>r.kind==='recovery')
    assert.ok(approval?.text.includes('无响应测试')&&approval.text.includes(check.affected[0].tasks[0].id),approval?.text)
    assert.equal(next.health.unknownWrites,turn+1)
    assert.equal(next.health.runs,0)
    assert.ok((await recover(frozen,'confirm',check.ticket)).failure)
    const stillCurrent=await call('info')
    assert.equal(stillCurrent.started,0)
    assert.equal(stillCurrent.resumed,1)
    assert.equal(stillCurrent.executed,0)
    assert.notEqual(stillCurrent.pid,sample.pid)
    gone(sample.pid)
    gone(sample.helper)
    assert.equal((await lookup('stall',id)).state,'error')
    const ledger=await rpc('tasks.snapshot')
    assert.equal(ledger.recent.filter(item=>item.source==='stall'&&item.runId===id).length,1)
    assert.equal((await get('guard')).health.instance,guard.health.instance)
    assert.equal(await slow('count'),turn)
    console.log('PASS recovery '+turn+' reaped both processes, preserved unknown writes, one interrupted task and no restart replay')
  }

  // A disconnected replacement and a live one that rejected resume need
  // different recovery actions. Neither may accept ordinary calls.
  const previous=await inspect(),sample=await call('info')
  await mode('exit')
  const clean=await recover(previous,'prepare')
  assert.equal(clean.force,false)
  assert.equal((await recover(previous,'confirm',clean.ticket)).state,'recovering')
  const failed=await until(inspect,s=>s.health.phase==='terminated'&&s.health.recovery==='manual','failed replacement')
  assert.notEqual(failed.health.instance,previous.health.instance)
  gone(sample.pid)
  gone(sample.helper)
  assert.ok((await recover(previous,'retry')).failure)
  assert.equal((await call('info')).failure,'notDispatched')
  await mode('reject')
  assert.equal((await recover(failed,'retry')).state,'recovering')
  const refused=await until(inspect,s=>s.health.phase==='online'&&s.background==='failed'&&s.health.recovery==='manual','refused resume')
  assert.equal((await call('info')).failure,'notDispatched')
  assert.ok((await recover(refused,'retry')).failure)
  assert.equal((await get('guard')).health.instance,guard.health.instance)
  await mode('ok')
  const again=await recover(refused,'prepare')
  assert.equal(again.force,false)
  assert.equal((await recover(refused,'confirm',again.ticket)).state,'recovering')
  const live=await until(inspect,s=>ready(s)&&s.background==='ready','manual recovery')
  assert.notEqual(live.health.instance,refused.health.instance)
  assert.equal(live.health.unknownWrites,3)
  const final=await call('info')
  assert.deepEqual([final.started,final.resumed,final.executed],[0,1,0])
  console.log('PASS replacement failure before handshake and during resume, manual retry never restarts business work')
}
