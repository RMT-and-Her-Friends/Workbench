import test from 'node:test'
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'

test('构建后的界面仅依赖工作区与任务摘要',async()=>{
  const doc=JSON.parse(await readFile('dist/plugin.json','utf8'))
  const ext=doc.extensions['local.rmt.workbench']
  assert.deepEqual(ext.frontend.permissions,['workspace','tasks.summary'])
  assert.equal(ext.requires.runtime,undefined)
  assert.doesNotMatch(await readFile('dist/main.js','utf8'),/from ['"]nanoid['"]/)
})
