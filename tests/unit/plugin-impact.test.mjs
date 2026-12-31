import test from 'node:test'
import assert from 'node:assert/strict'
import {pluginImpact} from '../../packs/macro/plugin-impact.js'
import {definitionMigration} from '../../packs/macro/definition-migration.js'

const tool={kind:'tool',plugin:'widgets',rawName:'count',server:'counter',definition:'saved',args:{}}
const spec={...tool,group:'external',macroDefinition:'current',definition:'full',equivalentMacroDefinition:'saved'}
const macro=(id,steps,triggers=[])=>({id,kind:'macro',steps,triggers})
const call=macroId=>({kind:'call',macroId})
const timer={kind:'interval',seconds:7200,enabled:true}

test('a scheduled parent inherits nested plugin actions but not a child detector',()=>{
  const monitor={kind:'event',node:tool,enabled:true}
  const items=[macro('first',[call('second')],[timer]),macro('second',[{kind:'group',body:[call('third')]}]),
    macro('third',[tool,call('second')]),macro('fourth',[{...call('first'),disabled:true}],[timer]),
    macro('source',[],[monitor,timer]),macro('other',[call('source')],[timer])]
  const result=pluginImpact(items,'widgets',[spec])
  assert.deepEqual([...result.affected].sort(),['first','second','third'])
  assert.deepEqual(result.rows.map(r=>r.item.id),['first','second','third','source'])
  assert.deepEqual(result.rows[0].via,['second'])
  assert.deepEqual(result.rows[0].triggers,[timer])
  assert.deepEqual(result.rows[3].triggers,[monitor])
})

test('disabled references stay visible, literal lookalikes and unrelated tools are ignored',()=>{
  const old={...tool,definition:'changed'}
  const items=[macro('a',[{kind:'group',disabled:true,body:[old]}],[timer]),
    macro('b',[{...tool,plugin:'other',args:{x:tool}}])]
  const {rows,issues,affected}=pluginImpact(items,'widgets',[spec])
  assert.equal(affected.size,0)
  assert.equal(rows.length,1)
  assert.equal(rows[0].refs[0].inactive,true)
  assert.equal(rows[0].triggers.length,0)
  assert.equal(issues.length,1)
  assert.equal(issues[0].node,old)
})

test('post-update checks do not migrate or authorize anything, explicit migration stays scoped',()=>{
  const second={...tool,plugin:'other'}
  const items=[macro('m',[{...tool},second],[timer])]
  const tools=[spec,{...spec,plugin:'other'}],saved=structuredClone(items)
  assert.equal(pluginImpact(items,'widgets',tools).changes.length,1)
  assert.deepEqual(items,saved)
  definitionMigration(items,tools,'widgets').apply()
  assert.equal(items[0].steps[0].definition,'current')
  assert.deepEqual(second,saved[0].steps[1])
  assert.deepEqual(items[0].triggers,[timer])
})

test('implicit tools behind locators are included in the impact review',()=>{
  const items=[macro('a',[{kind:'target',scope:'window',locators:[{type:'image',args:{}}]}])]
  const result=pluginImpact(items,'rmt-vision',[])
  assert.equal(result.issues[0].node.rawName,'find_image')
  assert.deepEqual(result.rows[0].refs.map(r=>r.tool),['find_image'])
})

test('window probes depend on the desktop service without affecting unrelated schedules',()=>{
  const probe={kind:'monitor',node:{...tool,plugin:'rmt-vision',server:'vision',args:{window_id:{$window:'sample'}}}}
  const result=pluginImpact([macro('a',[],[probe,timer])],'rmt-desktop',[])
  assert.deepEqual(result.rows[0].triggers,[probe])
  assert.equal(result.issues[0].where,'触发器 1')
})
