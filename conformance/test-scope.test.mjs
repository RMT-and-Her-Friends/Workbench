import assert from 'node:assert/strict'
import test from 'node:test'
import {architectureTarget,changes,pluginPath,select} from '../tools/test-scope.mjs'

test('plugin checks include shared contracts and fixtures without unrelated builds',()=>{
  const ui=select([pluginPath('island')+'main.js',pluginPath('task-center')+'style.css'])
  assert.deepEqual(ui.rust,[])
  assert(select([pluginPath('workbench')+'shell.js']).tests.includes('conformance/workbench-state.test.mjs'))
  assert(ui.tests.includes('conformance/task-service.test.mjs'))
  assert(ui.tests.includes('conformance/package-ui.test.mjs'))
  assert(!ui.tests.includes('conformance/fields.test.mjs'))
  const native=select([pluginPath('input')+'workbench.json',pluginPath('macro-service')+'main.rs'])
  assert(native.tests.includes('conformance/fields.test.mjs'))
  assert(native.rust.includes('packs/input'))
  assert(native.rust.includes('packs/macro-service'))
  assert(!native.rust.includes('.'))
  assert.deepEqual(select([pluginPath('macro-service')+'main.rs']).rust,['packs/macro-service'])
})

test('unknown comparisons and shared changes run the full suite while docs skip it',()=>{
  for(const files of [changes('0'.repeat(40),true),['sdk/service.mjs'],['Cargo.lock'],['unknown-file']]){
    assert(select(files).all)
  }
  const docs=select(['docs/版本交付.md','README.md'])
  assert(!docs.check.length&&!docs.tests.length&&!docs.rust.length)
  assert.throws(()=>pluginPath('../src'))
})

test('frozen migrations select the host and its version tests',()=>{
  for(const file of ['migrations/metadata-requirements.json','migrations/workspace-storage.json']){
    const result=select([file])
    assert.ok(result.rust.includes('.'))
    assert.ok(result.tests.includes('conformance/release-versions.test.mjs'))
  }
})

test('fault injection builds use the same private cache inside or outside the desktop suite',()=>{
  const cache=architectureTarget(false,'target')
  assert.match(cache,/rmt-architecture-[a-f0-9]{12}$/)
  assert.equal(architectureTarget(true,cache),cache)
  for(const dir of ['', 'target', cache+'-other'])assert.throws(()=>architectureTarget(true,dir),/独立构建目录/)
})
