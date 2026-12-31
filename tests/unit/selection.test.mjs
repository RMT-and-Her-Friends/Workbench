import test from 'node:test'
import assert from 'node:assert/strict'
import {stepSelection,removeSteps,shiftSteps,moveSteps} from '../../packs/macro/selection.js'

function fixture(){
  const [a,b,c,d,e,f,g]='abcdefg'.split('').map(id=>({id}))
  const choice={kind:'if',then:[b,c],else:[d,e]}
  const root=[a,choice,f,g],s=stepSelection()
  const nodes=()=>s.entries(root).map(e=>e.node)
  return {a,b,c,d,e,f,g,choice,root,s,nodes}
}

test('Ctrl toggles, Shift extends from a stable anchor across branches, Ctrl+Shift adds',()=>{
  const {a,b,c,d,e,g,choice,root,s,nodes}=fixture()
  s.pick(root,g)
  s.pick(root,d,{toggle:true})
  s.pick(root,c,{toggle:true,range:true})
  assert.deepEqual(nodes(),[c,d,g])
  s.pick(root,a,{range:true})
  assert.deepEqual(nodes(),[a,choice])
  s.pick(root,e,{range:true})
  assert.deepEqual(nodes(),[d,e])
  s.pick(root,d,{toggle:true})
  assert.deepEqual(nodes(),[e])
  s.reset()
  s.pick(root,b,{range:true})
  assert.deepEqual(nodes(),[b])
  s.all(root)
  assert.deepEqual(nodes(),root)
})

test('only outermost selections survive, and detached objects cannot reappear on undo',()=>{
  const {a,b,choice,root,s,nodes}=fixture()
  s.select([b,choice,a])
  assert.deepEqual(s.entries(root),[{node:a,list:root,index:0},{node:choice,list:root,index:1}])
  s.pick(root,choice,{toggle:true})
  assert.deepEqual(nodes(),[a])
  root[0]={...a}
  assert.deepEqual(nodes(),[])
  root[0]=a
  assert.deepEqual(nodes(),[])
})

test('deletion follows branch order through inline, try and flow, ignoring probes',()=>{
  const {a,b,c,d,e,f,g,s}=fixture()
  const flow={kind:'flow',probe:g,branches:{z:[d,e],a:[f]}}
  const guard={kind:'try',body:[a],catch:[b],finally:[c,flow]}
  const root=[{kind:'inline',body:[guard]}]
  s.select([f,g,b,a,e,c])
  const entries=s.entries(root)
  assert.deepEqual(entries.map(e=>e.node),[a,b,c,e,f])
  assert.equal(removeSteps(entries),true)
  assert.deepEqual(guard.finally,[flow])
  assert.deepEqual(flow.branches,{z:[d],a:[]})
  assert.equal(removeSteps(s.entries(root)),false)
})

test('shift preserves blocks and respects independent branch boundaries',()=>{
  const {a,b,c,d,e,f,g,choice,root,s}=fixture()
  s.select([a,c,d,f,g])
  assert.equal(shiftSteps(s.entries(root),-1),true)
  assert.deepEqual(root,[a,f,g,choice])
  assert.deepEqual(choice.then,[c,b])
  assert.deepEqual(choice.else,[d,e])
  assert.equal(shiftSteps(s.entries(root),-1),false)
  assert.equal(shiftSteps(s.entries(root),1),true)
  assert.deepEqual(root,[choice,a,f,g])
  assert.deepEqual(choice.then,[b,c])
  assert.deepEqual(choice.else,[e,d])
  assert.equal(shiftSteps(s.entries(root),1),false)
})

test('drag uses pre-removal positions and document order across branches',()=>{
  const {a,b,c,d,e,f,g,choice,root,s}=fixture()
  s.select([g,d,a,b])
  assert.equal(moveSteps(s.entries(root),choice.then,2),true)
  assert.deepEqual(root,[choice,f])
  assert.deepEqual(choice.then,[c,a,b,d,g])
  assert.deepEqual(choice.else,[e])
  for(const index of [1,3,5])assert.equal(moveSteps(s.entries(root),choice.then,index),false)
  assert.equal(moveSteps(s.entries(root),choice.then,0),true)
  assert.deepEqual(choice.then,[a,b,d,g,c])
})

test('drag into an empty descendant rejects the entire move',()=>{
  const {a,choice,root,s}=fixture()
  const inner={kind:'inline',body:[]}
  choice.else.push(inner)
  const before=structuredClone(root)
  s.select([a,choice])
  assert.equal(moveSteps(s.entries(root),inner.body,0),false)
  assert.deepEqual(root,before)
  assert.equal(moveSteps([],root,0),false)
})
