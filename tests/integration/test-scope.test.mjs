import assert from 'node:assert/strict'
import test from 'node:test'
import {readFileSync} from 'node:fs'
import {architectureTarget,changes,docsOnly,pluginPath,readBaseJSON,select} from '../../tools/checks/test-scope.mjs'

test('plugin checks include shared contracts and fixtures without unrelated builds',()=>{
  const ui=select([pluginPath('island')+'main.js',pluginPath('task-center')+'style.css'])
  assert.deepEqual(ui.rust,[])
  assert(select([pluginPath('workbench')+'shell.js']).tests.includes('tests/unit/workbench-state.test.mjs'))
  assert(ui.tests.includes('tests/integration/task-service.test.mjs'))
  assert(ui.tests.includes('tests/integration/package-ui.test.mjs'))
  assert(!ui.tests.includes('tests/unit/fields.test.mjs'))
  const native=select([pluginPath('input')+'workbench.json',pluginPath('macro-service')+'main.rs'])
  assert(native.tests.includes('tests/unit/fields.test.mjs'))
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

test('纯文档才能跳过 PR 测试，插件与核心混改仍执行完整检查',()=>{
  assert.ok(docsOnly(['docs/指南.md','README.md','packs/island/README.md']))
  for(const files of [null,[],['docs/指南.md','packs/island/main.js']])assert.equal(docsOnly(files),false)
  for(const file of ['src/main.rs','sdk/platform/isolated.js','crates/runtime/src/lib.rs',
    'packs/local-path/src/lib.rs','packs/window/src/lib.rs','packs/server/src/lib.rs',
    'packs/workbench/index.html','tools/verify.mjs','.github/workflows/ci.yml','Cargo.lock']){
    assert.ok(select(['packs/island/main.js',file]).all,file)
  }
})

test('界面插件版本记录缺少可比较的基线时保留宿主检查',()=>{
  const files=['packs/task-center/plugin.json']
  assert.deepEqual(select(files).rust,['.'])
  assert.ok(select([...files,'tools/release/release-impact.json']).all)
  assert.ok(select(['tools/release/release-impact.json'],readBaseJSON('HEAD')).all)
})

test('单个界面插件升版仍核对版本与契约，权限或其他包变动扩大检查范围',()=>{
  const manifest='packs/task-center/plugin.json',impact='tools/release/release-impact.json'
  const files=[manifest,impact]
  function previous(file){
    const value=JSON.parse(readFileSync(new URL('../../'+file,import.meta.url)))
    if(file===manifest)value.version='0.0.1'
    else value['rmt-task-center'].version='0.0.1'
    return value
  }
  const ui=select(files,previous)
  assert.deepEqual(ui.rust,[])
  for(const name of ['package-ui','task-service','release-versions','release-contracts'])
    assert.ok(ui.tests.some(file=>file.endsWith('/'+name+'.test.mjs')),name)
  assert.deepEqual(select(files,file=>{
    const value=previous(file)
    if(file===manifest)value.extensions['local.rmt.workbench'].frontend.permissions=[]
    return value
  }).rust,['.'])
  assert.ok(select(files,file=>{
    const value=previous(file)
    if(file===impact)delete value['rmt-workbench']
    return value
  }).all)
})

test('修改宿主的资料归属或更新器会选中宿主和版本检查',()=>{
  for(const file of ['src/plugins/install/data.rs','src/bin/rmt-updater.rs']){
    const result=select([file])
    assert.ok(result.rust.includes('.'))
    assert.ok(result.tests.includes('tests/distribution/release-versions.test.mjs'))
  }
})

test('fault injection builds use the same private cache inside or outside the desktop suite',()=>{
  const cache=architectureTarget(false,'target')
  assert.match(cache,/rmt-architecture-[a-f0-9]{12}$/)
  assert.equal(architectureTarget(true,cache),cache)
  for(const dir of ['', 'target', cache+'-other'])assert.throws(()=>architectureTarget(true,dir),/独立构建目录/)
})
