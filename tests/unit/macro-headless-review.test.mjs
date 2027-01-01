import test from 'node:test'
import assert from 'node:assert/strict'
import {connectWorkspace} from '../../sdk/workspace.js'

const pending=[]
const workspace={request(method,params){
  assert.equal(method,'macro.prepareAutomation')
  const request=Promise.withResolvers()
  pending.push({...request,params})
  return request.promise
}}
const services={discover:async()=>({supports:()=>true})}
connectWorkspace({contextFor:()=>({workspace,services}),detail:e=>e.message})
const {reviewArchive}=await import('../../packs/macro/triggers.js')
const {discoverFeatures}=await import('../../packs/macro/bridge.js')
await discoverFeatures()

const params={macroId:'archive',revision:'saved',triggers:[{kind:'interval',enabled:true,seconds:300}]}
const proposal=ticket=>({headlessAvailable:true,review:{ticket,summary:[ticket]}})
const original=globalThis.document

async function panel(t,initial=proposal('定时')){
  t.after(()=>{globalThis.document=original})
  const controls={}
  globalThis.document={
    createElement:()=>({
      dataset:{},checked:false,focus(){},remove(){},
      append(...nodes){for(const node of nodes)if(node.dataset?.role)controls[node.dataset.role]=node},
      showModal(){this.open=true},
      close(value){this.open=false;this.returnValue=value;this.onclose()}
    }),
    body:{append(){}}
  }
  const result=reviewArchive(params)
  const first=pending.shift()
  assert.deepEqual(first.params,params)
  first.resolve(initial)
  await new Promise(setImmediate)
  const check=controls['automation-headless']
  function toggle(checked){
    check.checked=checked
    const done=check.oninput()
    const request=pending.shift()
    assert.deepEqual(request.params,checked?{...params,headless:true,maxRunSeconds:null}:{...params,headless:false})
    return {...request,done}
  }
  return {check,toggle,result,allow:controls['automation-allow'],summary:controls['automation-summary']}
}

test('旧宏服务或当前规则不支持无界面授权时，仍可仅确认定时归档',async t=>{
  for(const initial of [{review:proposal('定时').review},{...proposal('定时'),headlessAvailable:false}]){
    const {check,allow,result}=await panel(t,initial)
    assert.equal(check,undefined)
    allow.onclick()
    assert.equal((await result).ticket,'定时')
  }
})

test('无界面启动默认关闭，切换后只接受最后一次核对的摘要与票据',async t=>{
  const {check,toggle,result,allow,summary}=await panel(t)
  assert.equal(check.checked,false)
  const earlier=toggle(true)
  assert.equal(allow.disabled,true)
  const latest=toggle(false)
  latest.resolve(proposal('仅定时'))
  await latest.done
  earlier.resolve(proposal('无界面'))
  await earlier.done
  assert.equal(summary.textContent,'仅定时')
  assert.equal(allow.disabled,false)
  allow.onclick()
  assert.equal((await result).ticket,'仅定时')
})

test('重新核对失败时丢弃已有的定时归档票据',async t=>{
  const {toggle,result,allow,summary}=await panel(t)
  const change=toggle(true)
  change.reject(Error('授权范围已过期'))
  await change.done
  assert.equal(allow.disabled,true)
  assert.equal(summary.textContent,'授权范围已过期')
  allow.onclick()
  assert.equal(await result,undefined)
})
