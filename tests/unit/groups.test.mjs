import test from 'node:test'
import assert from 'node:assert/strict'
import {groupSteps,ungroupSteps,groupViews} from '../../packs/macro/groups.js'
import {stepSelection} from '../../packs/macro/selection.js'
import {stepHistory} from '../../packs/macro/history.js'
import {hasExecutable} from '../../packs/macro/action-links.js'

const tool=id=>({id,kind:'tool',args:{}})
let id=0
const uuid=()=>'id'+(++id)

test('noncontiguous ranges and branches never reorder steps or cross a branch',()=>{
  const [a,b,c,d,e,f]=[1,2,3,4,5,6].map(tool)
  const branch={id:'b',kind:'if',then:[d,e],else:[f]}
  const list=[a,b,c,branch],before=structuredClone(list)
  const s=stepSelection()
  s.select([f,c,e,d,a])
  const groups=groupSteps(s.entries(list),uuid)
  assert.deepEqual(groups.map(g=>g.body),[[a],[c],[d,e],[f]])
  assert.equal(new Set(groups.map(g=>g.id)).size,4)
  assert.equal(list[1],b)
  s.select(groups)
  assert.deepEqual(ungroupSteps(s.entries(list),uuid),[a,c,d,e,f])
  assert.deepEqual(list,before)
})

test('removing a disabled group retains its note and never activates contained actions',()=>{
  const item={kind:'macro',steps:[tool('a'),tool('b')]},h=stepHistory(),s=stepSelection()
  s.all(item.steps)
  const [g]=groupSteps(s.entries(item.steps),uuid)
  g.disabled=true
  g.note='提醒'
  s.select([g])
  h.watch(item)
  ungroupSteps(s.entries(item.steps),uuid)
  h.record(item)
  assert.equal(hasExecutable(item.steps),false)
  assert.equal(item.steps[0].kind,'comment')
  assert.equal(item.steps[0].note,'提醒')
  assert.ok(item.steps.slice(1).every(n=>n.disabled))
  h.move(item,'undo')
  assert.equal(item.steps[0],g)
  assert.ok(g.body.every(n=>!n.disabled))
  assert.equal(g.note,'提醒')
  h.move(item,'redo')
  assert.equal(hasExecutable(item.steps),false)
})

test('nested groups reveal their ancestors without creating persisted edits',()=>{
  const views=groupViews(),group={id:'g',kind:'group',title:'外',body:[]}
  const inner={...group,id:'inner',title:'内'}
  group.body.push(inner)
  const saved=structuredClone(group)
  const a={},b={parentElement:a},ta={},tb={}
  views.bind(group,a,ta)
  views.bind(inner,b,tb)
  ta.onclick()
  tb.onclick()
  assert.ok(a.hidden&&b.hidden)
  views.expose({parentElement:b})
  assert.equal(a.hidden,false)
  assert.equal(b.hidden,false)
  assert.equal(tb.ariaExpanded,'true')
  assert.deepEqual(group,saved)
})
