import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {create} from '../../packs/plugin-studio/templates.js'

test('new templates target the same supported host major as the studio',()=>{
  const host=doc=>doc.extensions['local.rmt.workbench'].requires.host
  const studio=JSON.parse(readFileSync(new URL('../../packs/plugin-studio/plugin.json',import.meta.url)))
  assert.equal(host(studio),'>=1.0.0, <2.0.0')
  for(const kind of ['counter','note','tasks','blank']){
    const files=create(kind,'my-plugin','示例')
    assert.equal(host(JSON.parse(files['plugin.json'])),host(studio),kind)
  }
})
