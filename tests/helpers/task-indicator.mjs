// Two independently installed windows, one public service and a client.
// The service records its effects only after the host releases admission.
import assert from 'node:assert/strict'
import {setTimeout as delay} from 'node:timers/promises'
import {Cdp,getTargets,waitTarget} from './windows.mjs'

export async function installIndicator(install){
  const capabilities=['services.bindings.v1','tasks.indicator.v1','tasks.admission.v1','tasks.continuation.v1']
  const contract={publisher:'example.lab',contractId:'transfer'}
  await install('transfer',{requires:{runtime:{node:'>=22'},capabilities},runtimeService:{
    api:1,script:'server.mjs',provides:{transfer:1},taskSource:'transfer',
    contract:{...contract,requires:['transfer.use'],operations:{
      send:{write:true,task:{opens:'send'},result:{type:'string'}},counts:{result:{type:'string'}}
    }}
  }},`import {serve} from './service.mjs'
    await serve('transfer',1,ctx=>{
      let started=0,stopped=0
      ctx.register('send',async(_,{admitTask})=>{
        const job=await admitTask({id:'local',name:'Sample transfer',indicator:true,stop(){stopped++}})
        started++
        return job.taskId
      })
      ctx.register('counts',()=>started+'/'+stopped)
    })`)
  await install('sender',{requires:{capabilities:['services.bindings.v1']},frontend:{
    api:1,permissions:[],views:['titlebar'],requiresServices:{transfer:1},serviceContracts:{transfer:contract},
    servicePermissions:{transfer:['transfer.use']}
  }},`export async function activate(ctx){
    const service=await ctx.services.discover('transfer',1)
    const button=ctx.views.h('button','','Transfer')
    button.dataset.role='indicator-send'
    button.onclick=async()=>{
      let result
      try{result=await service.call('send',{},{timeout:8000})}catch{result='refused'}
      button.dataset.field=result
      button.dataset.state=await service.call('counts',{})
    }
    ctx.views.mount('titlebar',button)
  }`)
  await install('screen',{requires:{capabilities:['tasks.indicator.v1']},frontend:{
    api:1,permissions:['tasks.summary','tasks.indicator','windows.overlay'],views:[],
    window:{feed:'tasks.summary',title:'Secondary display',width:300,height:64}
  }},'export function activate(){}',`<!doctype html><title>Secondary display</title><body><script>
    const send=m=>window.ipc.postMessage(JSON.stringify(m))
    let row,count=0
    window.onTasks=({active})=>{
      row=active.find(t=>t.indicator)
      document.body.textContent=row?.name||''
      send({visible:!!row,position:'left',fullscreen:false})
    }
    window.onTaskIndicator=indicator=>requestAnimationFrame(()=>{
      if(!row||document.hidden)return
      send({indicator,ids:[row.id]})
      document.body.dataset.proofs=++count
    })
    window.ipc.postMessage('ready')
  </script>`)
}

export async function checkIndicator({ui,port,rpc,toggle,click,role,el,wait,idle}){
  const active=async id=>(await rpc('tasks.snapshot')).active.find(t=>t.id===id)
  const key=role('indicator-send'),btn=el(key)
  const windows=t=>t.type==='page'&&t.url.includes('overlay.localhost')
  await toggle('transfer',true)
  await click(role('updates'))
  await click('[data-plugin="meter-sender"] '+role('updates-providers'))
  await click('[data-candidate="meter-transfer"] '+role('updates-bind'))
  await wait(idle+'&&document.querySelector(".updates-status").textContent.includes("已选择 meter-transfer")')
  await click(role('updates-close'))
  await toggle('sender',true)
  const primary=await waitTarget(port,windows)
  const island=await Cdp.open(primary.webSocketDebuggerUrl)
  let second
  try{
    await click(key)
    await wait(btn+'?.dataset.state')
    assert.equal(await ui(btn+'.dataset.state'),'1/0')
    const job=await ui(btn+'.dataset.field')
    assert.equal((await active(job))?.state,'running')
    await island.wait('document.querySelector("main").dataset.id==='+JSON.stringify(job)+'&&!document.hidden')
    await toggle('screen',true)
    const target=await waitTarget(port,t=>windows(t)&&t.id!==primary.id)
    second=await Cdp.open(target.webSocketDebuggerUrl)
    await second.wait('Number(document.body.dataset.proofs)>=2')
    assert.equal(await second.eval('document.body.textContent'),'Sample transfer')
    await toggle('rmt-island',false)
    await delay(2500)
    assert.equal((await active(job))?.state,'running')
    assert.ok(!(await getTargets(port)).some(t=>t.id===primary.id))
    console.log('PASS independent display sustains a task after unloading the default window')
    await second.send('Page.setWebLifecycleState',{state:'frozen'})
    try{
      const until=Date.now()+6500
      while(await active(job)&&Date.now()<until)await delay(100)
      const final=(await rpc('tasks.snapshot')).recent.filter(t=>t.id===job)
      assert.deepEqual(final.map(t=>t.state),['stopped'])
    }finally{await second.send('Page.setWebLifecycleState',{state:'active'})}
    await toggle('screen',false)
    await click(key)
    await wait(btn+'.dataset.field==="refused"')
    await wait(btn+'.dataset.state==="1/1"')
    await toggle('rmt-island',true)
    assert.equal((await rpc('tasks.snapshot')).active.some(t=>t.indicator),false)
    console.log('PASS frozen last window stops original executor once, absent windows refuse a second effect')
  }finally{
    island.close()
    second?.close()
  }
  await toggle('sender',false)
  await toggle('transfer',false)
}
