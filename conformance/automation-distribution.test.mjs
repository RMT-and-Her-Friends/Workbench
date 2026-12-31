import {productPackages} from '../tools/build-product.mjs'
import test from 'node:test'
import assert from 'node:assert/strict'
import {sourceInventory,nativeServices} from '../tools/release-sources.mjs'

test('自动化发行保留宏与通用工具，不再交付旧聊天、智能体、模型或其适配器',()=>{
  const packages=sourceInventory()
  for(const name of ['rmt-macro','rmt-macro-service','rmt-workbench','rmt-task-center','rmt-conversation'])
    assert.ok(packages.get(name)?.bundled,name)
  const retired=['rmt-chat','rmt-ai-service','rmt-model-service','rmt-model-settings','rmt-agent-service','rmt-conversation-service','rmt-macro-adapter']
  assert.deepEqual(retired.filter(name=>packages.has(name)||nativeServices().includes(name)||productPackages('win32').includes(name)),[])
})
