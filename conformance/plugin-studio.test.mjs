import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {create} from '../packs/plugin-studio/templates.js'
import {buildPrompt,parseDraft} from '../packs/plugin-studio/ai-draft.js'

const reply=files=>JSON.stringify({summary:'调整界面',files})
test('new templates target the same supported host major as the studio',()=>{
  const host=doc=>doc.extensions['local.rmt.workbench'].requires.host
  const studio=JSON.parse(readFileSync(new URL('../packs/plugin-studio/plugin.json',import.meta.url)))
  assert.equal(host(studio),'>=1.0.0, <2.0.0')
  for(const kind of ['counter','note','tasks','blank']){
    const files=create(kind,'my-plugin','示例')
    assert.equal(host(JSON.parse(files['plugin.json'])),host(studio),kind)
  }
})

test('a proposed edit preserves the draft, identity and UI-only package boundary',()=>{
  const files=create('counter','my-counter','我的计数器')
  const before=structuredClone(files)
  const next=files['main.js'].replace('count++','count+=2')
  const result=parseDraft(reply({'main.js':next}),files)
  assert.deepEqual(result.changes,[{name:'main.js',before:files['main.js'],after:next}])
  assert.deepEqual(result.files,{...before,'main.js':next})
  for(const patch of [{'../main.js':next},{'MAIN.js':next},{'style.css':null},{'main.js':'x'.repeat(262145)}]){
    assert.throws(()=>parseDraft(reply(patch),files))
  }
  const doc=JSON.parse(files['plugin.json'])
  doc.name='another'
  assert.throws(()=>parseDraft(reply({'plugin.json':JSON.stringify(doc)}),files))
  doc.name='my-counter'
  doc.extensions['local.rmt.workbench'].runtimeService={executable:'bin/program.exe'}
  assert.throws(()=>parseDraft(reply({'plugin.json':JSON.stringify(doc)}),files))
  assert.deepEqual(files,before)
})

test('a repair can use the last saved identifier but cannot change it',()=>{
  const files=create('blank','repair-demo','修复示例')
  const broken={...files,'plugin.json':'{'}
  const options={repairId:'repair-demo'}
  assert.match(buildPrompt({request:'修复清单',files:broken,...options}),/repair-demo/)
  const proposal=reply({'plugin.json':files['plugin.json']})
  assert.deepEqual(parseDraft(proposal,broken,options).files,files)
  assert.throws(()=>parseDraft(proposal,broken,{repairId:'different'}))
  assert.throws(()=>parseDraft(reply({'plugin.json':'{bad'}),broken,options))
})
