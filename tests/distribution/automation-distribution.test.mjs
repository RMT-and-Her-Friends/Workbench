import {readFileSync} from 'node:fs'
import {productPackages} from '../../tools/build-product.mjs'
import test from 'node:test'
import assert from 'node:assert/strict'
import {sourceInventory,nativeServices} from '../../tools/release/release-sources.mjs'

test('自动化发行保留宏与通用工具，不再交付旧聊天、智能体、模型或其适配器',()=>{
  const packages=sourceInventory()
  for(const name of ['rmt-macro','rmt-macro-service','rmt-workbench','rmt-task-center','rmt-conversation'])
    assert.ok(packages.get(name)?.bundled,name)
  const retired=['rmt-chat','rmt-ai-service','rmt-model-service','rmt-model-settings','rmt-agent-service','rmt-conversation-service','rmt-macro-adapter']
  assert.deepEqual(retired.filter(name=>packages.has(name)||nativeServices().includes(name)||productPackages('win32').includes(name)),[])
})

test('发行清单只选择包和展示顺序，受信工具策略由契约库单独维护',()=>{
  const load=file=>JSON.parse(readFileSync(new URL('../../'+file,import.meta.url)))
  const policies=load('crates/tool-contract/src/policy.json')
  const selected=load('packs/bundled.json')
  const orders=new Set()
  const names=new Set()
  for(const item of selected){
    assert.deepEqual(Object.keys(item).sort(),['displayName','name','platform','stageOrder'])
    assert.ok(item.displayName.trim())
    assert.ok(['all','windows'].includes(item.platform))
    assert.ok(Number.isSafeInteger(item.stageOrder)&&!orders.has(item.stageOrder))
    assert.ok(!names.has(item.name))
    orders.add(item.stageOrder)
    names.add(item.name)
    assert.equal(policies.filter(p=>p.name===item.name).length,1,item.name)
  }
})
