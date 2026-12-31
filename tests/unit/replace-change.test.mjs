import test from 'node:test'
import assert from 'node:assert/strict'
import {replacementRows} from '../../packs/macro/replace-fields.js'
import {replacementChange,prepareReplacement} from '../../packs/macro/replace-change.js'
import {stepHistory} from '../../packs/macro/history.js'

function fixture(){
  const items=['甲','乙'].map(id=>({kind:'macro',id,name:id,steps:[
    {kind:'group',id:'g',title:'分组',body:[
      {kind:'tool',id:'s',note:'旧',args:{nested:['旧值旧',{$var:'旧'}]}}
    ]}
  ]}))
  const rows=replacementRows(items,'旧').map(row=>({row,matches:row.matches}))
  return {library:{items},rows,steps:items.map(item=>item.steps[0].body[0])}
}

test('one staged save updates only checked occurrences and can delete and restore optional notes',()=>{
  const {library,rows,steps}=fixture()
  const before=structuredClone(library)
  rows[1].matches=rows[1].matches.slice(1)
  rows[2].matches=[]
  const change=replacementChange(rows,'')
  assert.equal(change.count,4)
  assert.deepEqual(change.owners,library.items)
  const plan=prepareReplacement(library,change)
  assert.deepEqual(library,before)
  plan.apply()
  assert.deepEqual(library,plan.draft)
  assert.equal(Object.hasOwn(steps[0],'note'),false)
  assert.equal(steps[1].note,'旧')
  assert.deepEqual(steps.map(s=>s.args.nested),[['旧值',{$var:'旧'}],['值',{$var:'旧'}]])
  prepareReplacement(library,change,'undo').apply()
  assert.deepEqual(library,before)
  prepareReplacement(library,change,'redo').apply()
  assert.deepEqual(library,plan.draft)
  assert.equal(library.items[0].steps[0].body[0],steps[0])
})

test('a stale macro, step or field rejects the whole batch before publishing any writes',()=>{
  for(const mutate of [
    ({library})=>library.items.pop(),
    ({library})=>library.items[1].steps[0].body.unshift({id:'other'}),
    ({steps})=>delete steps[1].args,
    ({steps})=>steps[1].args.nested[0]='其他'
  ]){
    const data=fixture()
    const change=replacementChange(data.rows,'新')
    mutate(data)
    const before=structuredClone(data.library)
    assert.throws(()=>prepareReplacement(data.library,change),/已变化/)
    assert.deepEqual(data.library,before)
  }
})

test('combined validation catches jointly emptied fields while tolerating existing issues',()=>{
  const {library,steps,rows}=fixture()
  const change=replacementChange(rows,'')
  const validate=step=>!step.note&&step.args.nested[0]==='值'?'缺少匹配条件':''
  assert.throws(()=>prepareReplacement(library,change,undefined,validate),/甲.*缺少匹配条件/)
  assert.equal(steps[0].note,'旧')
  assert.doesNotThrow(()=>prepareReplacement(library,change,undefined,()=>'插件离线'))
  assert.throws(()=>replacementChange(rows,'旧'),/没有需要/)
  assert.throws(()=>replacementChange([],'新'),/没有需要/)
})

test('linked undo waits for intervening edits and resolves restored nested fields by path',()=>{
  const {library,steps,rows}=fixture()
  const [a,b]=library.items
  const history=stepHistory()
  library.items.forEach(history.watch)
  const change=replacementChange(rows,'新')
  prepareReplacement(library,change).apply()
  history.commitLinked(change)
  steps[1].args.nested[0]='另外的编辑'
  history.record(b)
  assert.throws(()=>history.linkedAt(a,'undo',library.items),/乙.*历史/)
  history.move(b,'undo',library.items)
  assert.equal(history.linkedAt(a,'undo',library.items),change)
  prepareReplacement(library,change,'undo').apply()
  history.commitLinked(change,'undo')
  assert.deepEqual(steps.map(s=>s.args.nested[0]),['旧值旧','旧值旧'])
  assert.equal(history.linkedAt(b,'redo',library.items),change)
  assert.throws(()=>history.linkedAt(b,'redo',[b]),/已移除/)
  assert.equal(history.can(b,'redo'),false)
})

for(const reason of ['delete','synchronize','trim','linked trim']){
  test('losing one replacement owner prunes dependent undo but preserves later edits: '+reason,()=>{
    const {library,steps,rows}=fixture(),[a,b]=library.items
    const history=stepHistory()
    library.items.forEach(history.watch)
    steps[0].disabled=true
    history.record(a)
    const change=replacementChange(rows,'新')
    prepareReplacement(library,change).apply()
    history.commitLinked(change)
    steps[0].note='后续编辑'
    history.record(a)
    assert.ok(history.hasLinked(b))
    if(reason==='delete'){
      library.items.pop()
      history.forget(b)
    }else if(reason==='synchronize'){
      steps[1].args={迁移:1}
      history.synchronize(b)
    }else{
      for(let i=1;i<=99;i++){
        steps[1].note=String(i)
        history.record(b)
      }
      assert.ok(history.hasLinked(a))
      steps[1].note='100'
      if(reason==='trim')history.record(b)
      else history.commitLinked({owners:[b]})
      assert.ok(history.can(b,'undo'))
    }
    assert.equal(history.hasLinked(a),false)
    assert.equal(history.hasLinked(b),false)
    history.move(a,'undo')
    assert.equal(steps[0].note,'新')
    assert.equal(steps[0].disabled,true)
    assert.equal(history.can(a,'undo'),false)
    history.move(a,'redo')
    assert.equal(steps[0].note,'后续编辑')
  })
}

for(const reason of ['delete','edit','linked edit']){
  test('branching after a replacement preserves only reachable redo snapshots: '+reason,()=>{
    const {library,steps}=fixture(),[a,b]=library.items
    const history=stepHistory()
    library.items.forEach(history.watch)
    steps[0].disabled=true
    history.record(a)
    const rows=replacementRows(library.items,'旧').map(row=>({row,matches:row.matches}))
    const change=replacementChange(rows,'新')
    prepareReplacement(library,change).apply()
    history.commitLinked(change)
    steps[0].note='后续编辑'
    history.record(a)
    history.move(a,'undo')
    prepareReplacement(library,change,'undo').apply()
    history.commitLinked(change,'undo')
    history.move(a,'undo')
    assert.ok(history.hasLinked(b))
    assert.throws(()=>history.linkedAt(b,'redo',library.items),/甲.*历史/)
    if(reason==='delete'){
      library.items.pop()
      history.forget(b)
    }else{
      steps[1].note='新分支'
      if(reason==='edit')history.record(b)
      else history.commitLinked({owners:[b]})
      assert.ok(history.can(b,'undo'))
    }
    assert.ok(history.can(a,'redo'))
    history.move(a,'redo')
    assert.equal(steps[0].disabled,true)
    assert.equal(steps[0].note,'旧')
    assert.equal(history.can(a,'redo'),false)
    assert.equal(history.can(b,'redo'),false)
    assert.equal(history.hasLinked(a),false)
  })
}
