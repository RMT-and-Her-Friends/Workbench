import test from 'node:test'
import assert from 'node:assert/strict'
import {connect,request} from '../../sdk/frame-api.js'

test('工作区通过工具管理通道查看和撤回能力授权',async()=>{
  const sent=[]
  connect({services:{call:()=>assert.fail('授权管理不应交给插件提供的服务')}},{},
    (...args)=>sent.push(args))
  await request('tools.consents')
  await request('tools.revokeConsent',{id:'only-this-entry'})
  assert.deepEqual(sent,[
    ['tools','tools.consents',undefined],
    ['tools','tools.revokeConsent',{id:'only-this-entry'}]
  ])
})

test('工作台断开时区分授权列表读取失败和撤回结果未知，不重发撤回请求',async()=>{
  globalThis.window=new EventTarget()
  const {request:send}=await import('../../sdk/platform/protocol.js')
  const sent=[]
  window.rmtPost=raw=>sent.push(JSON.parse(raw).method)
  const list=send('tools.consents')
  const revoke=send('tools.revokeConsent',{id:'only-this-entry'})
  window.rmtDisconnect()
  await assert.rejects(list,{code:'disconnected'})
  await assert.rejects(revoke,{code:'writeUnknown'})
  assert.deepEqual(sent,['tools.consents','tools.revokeConsent'])
})
