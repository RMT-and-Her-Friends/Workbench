// Companion to service-bindings-windows. This package uses the public SDK,
// registers the same methods, task number and event on both channels, and
// only stalls its own private process.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFile,mkdir,readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'

const abilities=[['measure',1],['export',2]]
const reference=id=>({publisher:'sample.lab',contractId:id})
export async function installChannels(install){
  const channels=Object.fromEntries(abilities.map(([id])=>[id,{
    taskSource:'shared',permissions:id==='measure'?['journal.write']:['tools.catalog'],
    contract:{...reference(id),drain:true,requires:[id+'.read'],toolSets:{browse:'interactive'},
      operations:{read:{},start:{write:true,task:{opens:'sample'}},block:{write:true},
        take:{write:true,task:{takesOver:'sample',field:'job'},requires:[id+'.take'],
          params:{type:'object',required:['job'],maxProperties:1,properties:{job:{type:'string'}}},result:{type:'string'}},
        redeem:{task:{continues:'sample',field:'job'},
          params:{type:'object',required:['job','seal'],properties:{job:{type:'string'},seal:{type:'string'}}},result:{type:'boolean'}},
        pending:{task:{continues:'sample',field:'job'},params:{type:'object',required:['job'],properties:{job:{type:'string'}}},
          result:{type:'integer'}},
        decide:{write:true,task:{continues:'sample',field:'job'},
          approval:{kind:'action',field:'choice',target:'job',choices:{record:'Record sample'}},
          params:{type:'object',required:['job','choice','revision'],properties:{
            job:{type:'string'},choice:{type:'string'},revision:{type:'integer'}}},result:{type:'string'}}
      },events:{sample:{type:'string'}}}
  }]))
  await install('pair',{
    requires:{runtime:{node:'>=22'},capabilities:['services.bindings.v1','services.channels.v1','services.drain.v1','tasks.admission.v1','tasks.continuation.v1','tasks.handover.v1']},
    runtimeService:{api:1,script:'server.mjs',provides:Object.fromEntries(abilities),channels}
  },`import {serveChannels} from './service.mjs'
    import {existsSync} from 'node:fs'
    function implement(version){
      return {version,activate(ctx){
        let serial=0,revision=0,accepted=0
        const seals=new Map()
        ctx.register('take',({job},{handover,task})=>{
          if(!handover||job!==task.taskId||handover.to.name!=='meter-assistant'||accepted===revision)throw Error('cannot transfer')
          const seal='private-'+crypto.randomUUID()
          seals.set(handover.id,seal)
          return handover.accept(seal)
        })
        ctx.register('redeem',({job,seal},{task})=>job===task.taskId&&seals.get(task.interaction)===seal)
        ctx.on('drain',()=>true)
        ctx.register('read',()=>{
          const value=ctx.id+'-'+(++serial)
          ctx.emit('sample',value)
          return value
        })
        ctx.register('start',async(_,{admitTask})=>{
          let timer
          const task=await admitTask({id:'local',name:'Sample '+ctx.id,stop(){clearInterval(timer)}})
          revision++
          task.update({state:'running'})
          // The fixture's completion signal stays outside the installed files.
          const stage=new URL('../../update-test/',import.meta.url)
          if(ctx.id==='measure'&&existsSync(stage))timer=setInterval(()=>{
            if(!existsSync(new URL('done',stage)))return
            clearInterval(timer)
            task.finish('success','measurement complete')
          },100)
          return task.taskId
        })
        ctx.register('pending',({job},{task})=>{
          if(task.taskId!==job)throw Error('wrong job')
          return revision
        })
        ctx.register('decide',({job,choice,revision:seen},{task})=>{
          if(task.taskId!==job||choice!=='record'||revision!==seen||accepted===seen)throw Error('stale decision')
          accepted=seen
          return 'recorded-'+seen
        })
        ctx.register('block',()=>Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,45000))
      }}
    }
    await serveChannels({measure:implement(1),export:implement(2)})`)
  await install('assistant',{
    requires:{capabilities:['services.bindings.v1','tasks.handover.v1']},
    frontend:{api:1,permissions:['tasks.summary','tasks.handover'],views:['titlebar'],requiresServices:{measure:1},
      serviceContracts:{measure:reference('measure')},servicePermissions:{measure:['measure.read','measure.take']}}
  },`export async function activate(ctx){
    const channel=await ctx.services.discover('measure',1)
    let current
    const target=()=>current
    const update=({active})=>{
      current=active.find(t=>t.source==='service:meter-pair:measure')?.id
      read.dataset.taskId=current??''
    }
    const read=ctx.views.h('button','','Inspect')
    read.dataset.role='peer-read'
    update(ctx.tasks.snapshot())
    ctx.tasks.subscribe(update)
    const take=ctx.views.h('button','','Take')
    take.dataset.role='peer-take'
    async function display(button,action){
      const job=target()
      const done=String(Number(button.dataset.state||0)+1)
      try{
        const result=await action(job)
        button.textContent=String(result)
      }catch(e){button.textContent=e.code||e.message}
      button.dataset.state=done
    }
    read.onclick=()=>display(read,job=>channel.call('pending',{job}))
    take.onclick=()=>display(take,async job=>{
      const seal=await channel.call('take',{job})
      const result=await channel.call('redeem',{job,seal})
      return result?'accepted':'refused'
    })
    ctx.views.mount('titlebar',ctx.views.h('div','',read,take))
  }`)
  for(const [id,v] of abilities){
    await install('client-'+id,{
      requires:{capabilities:['services.bindings.v1']},
      frontend:{api:1,permissions:['tools.catalog','storage'],views:['titlebar'],requiresServices:{[id]:v},
        serviceContracts:{[id]:reference(id)},servicePermissions:{[id]:[id+'.read']}}
    },`export async function activate(ctx){
        const name='${id}',offered=await ctx.services.discover(name,${v})
        const button=ctx.views.h('button','',name)
        button.dataset.role='probe-'+name
        button.dataset.field=offered.toolSources.interactive
        const operations=name==='measure'?['read','start']:['read','start','block']
        await offered.on('sample',v=>{button.title=v})
        button.onclick=async()=>{
          const method=operations.shift()||'read'
          try{
            const value=await offered.call(method,{},{timeout:method==='block'?800:7000})
            if(method==='start')await ctx.storage.set('sample',value)
            button.textContent=value
          }
          catch(e){button.textContent=e.code||e.message}
          button.dataset.state=operations[0]||'read'
        }
        button.dataset.state='read'
        const answer=ctx.views.h('button','','decide')
        answer.dataset.role='answer-'+name
        answer.onclick=async()=>{
          try{
            const job=await ctx.storage.get('sample')
            const revision=await offered.call('pending',{job})
            answer.textContent=await offered.call('decide',{job,revision,choice:'record'})
          }catch(e){answer.textContent=e.code||e.message}
        }
        const controls=ctx.views.h('div','',button,answer)
        if(name==='measure'){
          const retry=ctx.views.h('button','','+')
          retry.dataset.role='probe-new-task'
          retry.onclick=async()=>{
            try{retry.textContent=await offered.call('start',{})}
            catch(e){retry.textContent=e.code||e.message}
          }
          controls.append(retry)
        }
        ctx.views.mount('titlebar',controls)
      }`)
  }
}

async function until(read,accept,label,ms=15000){
  const until=Date.now()+ms
  let last
  do{
    last=await read()
    if(accept(last))return last
    await delay(80)
  }while(Date.now()<until)
  throw new Error(label+' '+JSON.stringify(last))
}

export async function checkChannels({home,app,ui,rpc,toggle,role,el,click,wait,idle}){
  const pair='[data-plugin="meter-pair"] '
  const status=async()=>(await rpc('services.list')).filter(r=>r.plugin==='meter-pair')
  const domains=async()=>(await rpc('tools.catalog')).policyDomains.filter(r=>r.caller==='meter-pair')
  const box=id=>role('updates-allow-service')+'[value="'+id+'"]'
  const enable=async ids=>{
    await click(role('updates'))
    await click(pair+role('updates-enable'))
    await wait(el(box('export'))+'?.getClientRects().length')
    for(const [id] of abilities)assert.equal(await ui(el(box(id))+'.checked'),false)
    await click(role('updates-confirm'))
    await wait(idle+'&&document.querySelector(".updates-status").textContent.includes("至少选择")')
    for(const id of ids)await click(box(id))
    await click(role('updates-confirm'))
    await wait(idle+'&&'+el(pair+role('updates-disable'))+'?.getClientRects().length')
    await click(role('updates-close'))
    return app.reviews.findLast(r=>r.kind==='enable').text
  }
  const single=await enable(['measure'])
  assert.match(single,/measure v1/)
  assert.match(single,/写入日志/)
  assert.doesNotMatch(single,/export v2|读取工具目录/)
  assert.deepEqual((await status()).map(s=>s.name),['measure'])
  assert.deepEqual((await domains()).map(s=>s.endpoint.service),['measure'])
  await toggle('pair',false)
  const all=await enable(['measure','export'])
  for(const phrase of ['measure v1','export v2','写入日志','读取工具目录','共享同一进程和内存'])assert.ok(all.includes(phrase),all)
  const policies=await domains()
  assert.equal(new Set(policies.map(s=>s.id)).size,2)
  const probe=id=>el(role('probe-'+id))
  for(const [id] of abilities){
    await click(role('updates'))
    await click('[data-plugin="meter-client-'+id+'"] '+role('updates-providers'))
    await click('[data-candidate="meter-pair"] '+role('updates-bind'))
    await wait(idle+'&&document.querySelector(".updates-status").textContent.includes("已选择 meter-pair")')
    await click(role('updates-close'))
    await toggle('client-'+id,true)
    await wait(probe(id)+'?.dataset.field')
    assert.equal(await ui(probe(id)+'.dataset.field'),policies.find(p=>p.endpoint.service===id).id)
  }
  const command=async(id,op,condition)=>{
    await wait(probe(id)+'.dataset.state==='+JSON.stringify(op))
    await click(role('probe-'+id))
    return until(()=>ui(probe(id)+'.textContent'),condition,id+' '+op)
  }
  await command('measure','read',v=>v==='measure-1')
  await wait(probe('measure')+'.title==="measure-1"')
  assert.equal(await ui(probe('export')+'.title'),'')
  await command('export','read',v=>v==='export-1')
  await wait(probe('export')+'.title==="export-1"')
  assert.equal(await ui(probe('measure')+'.title'),'measure-1')
  const live=async()=>(await status()).map(row=>[row.name,row.health.instance,row.online,row.health.phase]).sort()
  const connections=await live()
  assert.ok(connections.length===2&&connections.every(([,instance,online,phase])=>instance&&online&&phase==='online'))
  const stamp=(await rpc('tools.catalog')).plugins.find(p=>p.name==='meter-pair').stamp
  for(const extra of [{allowServices:['measure']},{unexpected:true}]){
    const params={name:'meter-pair',stamp,enabled:false,...extra}
    const reason=await ui("import('./protocol.js').then(m=>m.request('plugins.setEnabled',"+
      JSON.stringify(params)+").then(()=>'',e=>e.detail||e.message))")
    assert.match(reason,/停用插件时不能指定服务授权|插件操作无效/)
    assert.deepEqual(await live(),connections,'invalid choices must not retire either connection')
  }
  console.log('PASS partial grant omits unapproved capabilities, native scope, independent consumers, events and tools')
  const tasks=new Map()
  for(const [id] of abilities){
    tasks.set(id,await command(id,'start',v=>v.length>=24))
  }
  assert.equal(new Set(tasks.values()).size,2)
  const refusal=await ui("import('./protocol.js').then(m=>m.request('updates.uninstall',"+
    JSON.stringify({name:'meter-pair',stamp})+").then(()=>'',e=>e.detail||e.message))")
  assert.match(refusal,/请先停用/)
  assert.deepEqual(await live(),connections,'拒绝卸载时保留共享服务实例')
  const running=(await rpc('tasks.snapshot')).active
  for(const [id,taskId] of tasks){
    assert.ok(running.some(row=>row.id===taskId&&row.source==='service:meter-pair:'+id))
  }
  await click(role('updates'))
  await click(pair+role('updates-disable'))
  const affected=el(role('updates-impact'))
  await wait(affected+'?.getClientRects().length')
  const work=await ui(affected+'.textContent')
  for(const [id,taskId] of tasks)assert.ok(work.includes('Sample '+id)&&work.includes(taskId),work)
  await click(role('updates-back'))
  await click(role('updates-close'))
  console.log('PASS disable preview includes both admitted jobs with no workspace contribution')
  await command('export','block',v=>v==='writeUnknown')
  const before=await until(status,list=>list.some(s=>s.name==='export'&&s.health.status==='unresponsive'),'frozen peer')
  const action=pair+role('updates-recover')+'[data-service="measure"]'
  const review=async deny=>{
    await click(role('updates'))
    await click(action)
    await wait(el(role('recovery-impact'))+'?.getClientRects().length')
    const content=await ui(el(role('recovery-impact'))+'.textContent')
    for(const [id,taskId] of tasks)assert.ok(content.includes('Sample '+id)&&content.includes(taskId),content)
    assert.match(content,/一并重启/)
    if(deny)app.denyNextReview('recovery')
    await click(role('updates-confirm'))
    await wait(idle+'&&document.querySelector(".updates-status").textContent.length')
    const message=await ui('document.querySelector(".updates-status").textContent')
    assert.match(message,deny?/未批准|取消/:/已请求重新/)
    const trusted=app.reviews.findLast(r=>r.kind==='recovery').text
    for(const [id,taskId] of tasks)assert.ok(trusted.includes('Sample '+id)&&trusted.includes(taskId),trusted)
    await click(role('updates-close'))
  }
  await review(true)
  assert.deepEqual((await status()).map(s=>s.health.instance).sort(),before.map(s=>s.health.instance).sort())
  await review(false)
  const next=await until(status,rows=>rows.length===2&&rows.every(s=>s.health.phase==='online'&&!s.health.recovery&&
    !before.some(b=>b.health.instance===s.health.instance)),'both reconnected')
  for(const s of next)assert.equal(s.health.unknownWrites,s.name==='export'?1:0)
  const results=await rpc('tasks.snapshot')
  for(const id of tasks.values()){
    assert.equal(results.recent.filter(t=>t.id===id&&t.state==='error').length,1)
    assert.ok(!results.active.some(t=>t.id===id))
  }
  await command('measure','read',v=>v==='measure-1')
  await command('export','read',v=>v==='export-1')
  console.log('PASS shared-process recovery shows both public tasks on both surfaces, rejection preserves both, restart does not replay work')
  const reload=async()=>{
    await ui('window.beforeReload=true;setTimeout(()=>location.reload(),20);true')
    await wait('!window.beforeReload&&document.documentElement.dataset.ready==="true"')
    if(!await ui(el(role('updates'))+'.getClientRects().length'))await click('.workspace-tabs button')
  }
  const startBoth=async()=>{
    await reload()
    for(const [id] of abilities){
      await wait(probe(id)+'?.dataset.field')
      await command(id,'read',v=>v.startsWith(id+'-'))
      tasks.set(id,await command(id,'start',v=>v.length>=24))
    }
    assert.equal(new Set(tasks.values()).size,2)
  }
  const panel=el(role('updates-drain-panel'))
  const phase=state=>wait(idle+'&&'+panel+'?.dataset.phase==='+JSON.stringify(state))
  const open=async begin=>{
    await click(role('updates'))
    await click(pair+role(begin?'updates-drain':'updates-drain-view'))
    if(begin)await click(role('updates-confirm'))
    await phase('waiting')
    const text=await ui(panel+'.textContent')
    for(const id of tasks.values())assert.ok(text.includes(id),text)
    const rows=await status()
    assert.ok(rows[0].drain.waitId&&rows.every(s=>s.drain.waitId===rows[0].drain.waitId&&!s.canDrain))
    return rows[0].drain.waitId
  }
  await startBoth()
  const first=await open(true)
  await click(role('updates-close'))
  await reload()
  const answer=role('answer-measure')
  const decisions=()=>app.reviews.filter(r=>r.kind==='decision')
  const count=decisions().length
  app.denyNextReview('decision')
  await click(answer)
  await until(()=>ui(el(answer)+'.textContent'),v=>v!=='decide','denied follow-up')
  assert.equal(decisions().length,count+1)
  assert.ok(decisions().at(-1).text.includes(tasks.get('measure')))
  await click(answer)
  await wait(el(answer)+'.textContent==="recorded-1"')
  assert.equal(decisions().length,count+2)
  await click(answer)
  await wait(el(answer)+'.textContent==="service"')
  assert.equal(decisions().length,count+3)
  assert.equal(await open(false),first)
  const jobs=(await rpc('tasks.snapshot')).active
  for(const taskId of tasks.values()){
    const job=jobs.find(j=>j.id===taskId)
    assert.ok(job)
    assert.equal((await rpc('tasks.control',{...job,action:'stop'})).dispatched,true)
  }
  await phase('ready')
  await click(role('updates-drain-cancel'))
  await wait(idle+'&&'+el(pair+role('updates-disable'))+'?.getClientRects().length')
  assert.ok((await status()).every(s=>!s.drain&&s.canDrain&&next.some(t=>t.health.instance===s.health.instance)))
  await click(role('updates-close'))
  await click(answer)
  await wait(el(answer)+'.textContent==="notDispatched"')
  assert.equal(decisions().length,count+3)
  console.log('PASS original workspace reload, denied then confirmed continuation, stale decision refused and terminal task no longer prompts')
  console.log('PASS service pause survives close and reload, allows both stops, cancel preserves the exact connection')
  // An optional workspace can read a summary but cannot interact until
  // the user, provider and host have agreed to the same live task.
  await click(role('updates'))
  await click('[data-plugin="meter-assistant"] '+role('updates-providers'))
  await click('[data-candidate="meter-pair"] '+role('updates-bind'))
  await wait(idle+'&&document.querySelector(".updates-status").textContent.includes("已选择 meter-pair")')
  await click(role('updates-close'))
  await toggle('assistant',true)
  await startBoth()
  const active=tasks.get('measure')
  const peer=async action=>{
    const target=role('peer-'+action)
    await wait(el(role('peer-read'))+'?.dataset.taskId==='+JSON.stringify(active))
    const serial=await ui('Number('+el(target)+'.dataset.state||0)')
    await click(target)
    await wait('Number('+el(target)+'.dataset.state)==='+(serial+1))
    return ui(el(target)+'.textContent')
  }
  const reviews=()=>app.reviews.filter(r=>r.kind==='handover')
  const proposals=reviews().length
  assert.equal(await peer('read'),'notDispatched')
  assert.equal(reviews().length,proposals)
  app.denyNextReview('handover')
  assert.notEqual(await peer('take'),'accepted')
  assert.equal(reviews().length,proposals+1)
  assert.equal(await peer('read'),'notDispatched')
  assert.equal(await peer('take'),'accepted')
  const prompt=reviews().at(-1).text
  for(const word of [active,'meter-client-measure','meter-assistant','meter-pair','measure v1','sample','pending','decide','redeem']){
    assert.ok(prompt.includes(word),prompt)
  }
  assert.ok(!prompt.includes(tasks.get('export'))&&!prompt.includes('private-'),prompt)
  assert.equal(await peer('read'),'2')
  await click(answer)
  await wait(el(answer)+'.textContent==="notDispatched"')
  assert.equal(decisions().length,count+3)
  await reload()
  assert.equal(await peer('read'),'2')
  assert.notEqual(await peer('take'),'accepted')
  assert.equal(reviews().length,proposals+2)
  const held=(await rpc('tasks.snapshot')).active
  for(const id of tasks.values()){
    const job=held.find(t=>t.id===id)
    assert.ok(job)
    assert.equal((await rpc('tasks.control',{...job,action:'stop'})).dispatched,true)
  }
  await until(()=>rpc('tasks.snapshot'),s=>!s.active.some(t=>[...tasks.values()].includes(t.id)),'handover stops')
  await toggle('assistant',false)
  console.log('PASS explicit handover, one task, new business credential, previous workspace refused, new owner survives reload')
  await startBoth()
  const second=await open(true)
  assert.notEqual(first,second)
  const force=role('updates-drain-force')
  assert.ok(!await ui('!!'+el(force)))
  await until(()=>ui('!!'+el(force)+'?.getClientRects().length'),Boolean,'real wait timeout',42000)
  const terminate=async deny=>{
    await click(force)
    const impact=el(role('termination-impact'))
    await wait(impact+'?.getClientRects().length')
    const text=await ui(impact+'.textContent')
    for(const id of tasks.values())assert.ok(text.includes(id),text)
    assert.ok(!text.includes('重启'))
    if(deny)app.denyNextReview('termination')
    await click(role('updates-confirm'))
    await wait(idle+'&&document.querySelector(".updates-status").textContent.length')
    const prompt=app.reviews.findLast(r=>r.kind==='termination').text
    assert.match(prompt,/强制结束/)
    for(const id of tasks.values())assert.ok(prompt.includes(id),prompt)
  }
  await terminate(true)
  assert.ok((await status()).every(s=>s.drain?.waitId===second&&s.health.phase==='online'))
  await click(role('updates-close'))
  assert.equal(await open(false),second)
  await terminate(false)
  await phase('closed')
  assert.ok((await status()).every(s=>s.drain.waitId===second&&s.health.phase==='terminated'))
  const final=await rpc('tasks.snapshot')
  for(const taskId of tasks.values()){
    assert.equal(final.recent.filter(j=>j.id===taskId&&j.state==='error').length,1)
    assert.ok(!final.active.some(j=>j.id===taskId))
  }
  await click(role('updates-drain-finish'))
  await click(role('updates-confirm'))
  await wait(idle+'&&'+el(pair+role('updates-enable'))+'?.getClientRects().length')
  assert.deepEqual(await status(),[])
  await click(role('updates-close'))
  await reload()
  assert.deepEqual(await status(),[])
  console.log('PASS real wait timeout, declined then approved native termination, task history and explicit final disable')

  const installed=path.join(home,'plugins','meter-pair')
  const stage=path.join(home,'update-test'),zip=path.join(home,'meter-pair-1.1.0.zip')
  const manifest=path.join(installed,'plugin.json'),server=path.join(installed,'server.mjs')
  const old=await readFile(manifest,'utf8'),source=await readFile(server,'utf8')
  const doc=JSON.parse(old)
  doc.version='1.1.0'
  doc.extensions['local.rmt.workbench'].runtimeService.channels.measure.permissions=[]
  await mkdir(stage)
  await writeFile(path.join(stage,'plugin.json'),JSON.stringify(doc))
  await writeFile(path.join(stage,'server.mjs'),source+'\n// 1.1.0\n')
  await copyFile(path.join(installed,'service.mjs'),path.join(stage,'service.mjs'))
  execFileSync('tar.exe',['-a','-cf',zip,'--','plugin.json','server.mjs','service.mjs'],{cwd:stage,windowsHide:true})
  const digest=createHash('sha256').update(await readFile(zip)).digest('hex')
  const current=async()=>(await rpc('updates.status')).plugins.find(p=>p.name==='meter-pair')
  const unchanged=async()=>{
    assert.equal(await readFile(manifest,'utf8'),old)
    assert.equal(await readFile(server,'utf8'),source)
    const p=await current()
    assert.ok(p.enabled&&p.stamp===stamp&&p.version==='1.0.0')
  }
  await enable(['measure','export'])
  await startBoth()
  const original=await live()
  await click(role('updates'))
  const upload=async()=>{
    await wait(idle+'&&!!'+el(role('updates-choose')))
    await ui(el(role('updates-file'))+'.value="";true')
    const dom=await app.main.send('DOM.getDocument')
    const picker=await app.main.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
    await app.main.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[zip]})
    await wait(idle+'&&!!'+el(role('updates-diff')))
    const diff=await ui(el(role('updates-diff'))+'.textContent')
    for(const part of ['1.0.0','1.1.0',stamp,digest,'写入日志','新声明'])assert.ok(diff.includes(part),diff)
    const preview=await ui('document.querySelector(".updates-body").textContent')
    for(const part of ['measure v1','export v2',...tasks.values()])assert.ok(preview.includes(part),preview)
    await click(role('updates-confirm'))
    await phase('waiting')
    const rows=await status()
    assert.ok(rows.length===2&&rows[0].drain.waitId&&rows.every(s=>s.drain.waitId===rows[0].drain.waitId))
    await unchanged()
    return rows[0].drain.waitId
  }
  const cancelled=await upload()
  await click(role('updates-drain-cancel'))
  await wait(idle+'&&!!'+el(pair+role('updates-disable')))
  assert.deepEqual(await live(),original)
  assert.ok((await status()).every(s=>!s.drain&&s.canDrain))
  await unchanged()
  assert.notEqual(await upload(),cancelled)
  await writeFile(path.join(stage,'done'),'finish')
  const terminal=async(id,state)=>until(()=>rpc('tasks.snapshot'),
    snapshot=>snapshot.recent.some(job=>job.id===tasks.get(id)&&job.state===state),id+' '+state)
  await terminal('measure','success')
  // The first channel is now idle. A fresh start must still be denied while
  // the second channel shares its pending update.
  await click(role('probe-new-task'))
  await wait(el(role('probe-new-task'))+'.textContent==="notDispatched"')
  await unchanged()
  await click(role('updates-stop-task')+'[data-task="'+tasks.get('export')+'"]')
  await terminal('export','stopped')
  await phase('ready')
  await unchanged()
  await click(role('updates-drain-finish'))
  await click(role('updates-confirm'))
  await wait(idle+'&&!!'+el(pair+role('updates-enable')))
  const updated=await current()
  assert.ok(!updated.enabled&&updated.stamp!==stamp&&updated.version==='1.1.0')
  assert.equal(await readFile(server,'utf8'),source+'\n// 1.1.0\n')
  assert.deepEqual(await status(),[])
  await click(role('updates-close'))
  console.log('PASS meter-pair 1.0.0 → 1.1.0, update cancelled then drained, new task denied, new revision disabled',
    {sha256:digest,previous:stamp,current:updated.stamp,success:tasks.get('measure'),stopped:tasks.get('export')})
}
