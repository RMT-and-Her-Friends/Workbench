import assert from 'node:assert/strict'
import test from 'node:test'
import {changes,pluginPath,select} from '../tools/test-scope.mjs'

test('plugin checks include shared contracts and fixtures without unrelated builds',()=>{
  const ui=select([pluginPath('chat')+'main.js',pluginPath('task-center')+'style.css'])
  assert.deepEqual(ui.rust,[])
  assert(ui.tests.includes('conformance/workbench-state.test.mjs'))
  assert(ui.tests.includes('conformance/task-service.test.mjs'))
  assert(ui.tests.includes('conformance/package-ui.test.mjs'))
  assert(!ui.tests.includes('conformance/fields.test.mjs'))
  const native=select([pluginPath('input')+'macro.json',pluginPath('macro-service')+'main.rs'])
  assert(native.tests.includes('conformance/fields.test.mjs'))
  assert(native.rust.includes('packs/input'))
  assert(native.rust.includes('packs/macro-service'))
  assert(!native.rust.includes('.'))
  assert.deepEqual(select([pluginPath('ai-service')+'main.rs']).rust,['packs/ai-service'])
})

test('unknown comparisons and shared changes run the full suite while docs skip it',()=>{
  for(const files of [changes('0'.repeat(40),true),['sdk/service.mjs'],['Cargo.lock'],['unknown-file']]){
    assert(select(files).all)
  }
  const docs=select(['docs/版本交付.md','README.md'])
  assert(!docs.check.length&&!docs.tests.length&&!docs.rust.length)
  assert.throws(()=>pluginPath('../src'))
})
