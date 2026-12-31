import test from 'node:test'
import assert from 'node:assert/strict'
import {windowIssue,windowLabel,windowSelector,windowChoices} from '../../packs/macro/window.js'
import {validateArgs} from '../../packs/macro/fields.js'
import {actionIssue} from '../../packs/macro/action.js'
import {targetIssue,targetSummary} from '../../packs/macro/target.js'

test('window conditions retain exact titles and never persist temporary window IDs',()=>{
  assert.equal(windowIssue('标题'),'')
  const row={title:'文档',process:'editor.exe',class:'Main',window_id:'opaque',width:300}
  const selector=windowSelector(row)
  assert.deepEqual(selector,{title:'文档',process:'editor.exe',class:'Main'})
  assert.equal(windowIssue(selector),'')
  assert.match(windowLabel(selector),/文档.*editor\.exe.*Main/)
  assert.match(windowLabel({titleContains:'文档'}),/标题含「文档」/)
  for(const invalid of [{},{title:''},{title:'A',titleContains:'B'},{process:'C:/editor.exe'},
    {process:' '},{class:'\u202e'},{titleContains:'🙂'.repeat(257)},row]){
    assert.ok(windowIssue(invalid))
  }
})

test('window choices preserve order, distinguish names and mark unresolved duplicates',()=>{
  const rows=[
    {title:'草稿',class:'A',process:'note.exe'},
    {title:'其他',class:'A',process:'note.exe'},
    {title:'草稿',class:'B',process:'note.exe'},
    {title:'草稿',class:'A',process:'NOTE.EXE'},
    {title:'草稿',class:'B',process:''}
  ]
  const choices=windowChoices(rows)
  assert.deepEqual(choices.map(c=>c.row),rows)
  assert.deepEqual(choices.map(c=>c.ambiguous),[true,false,false,true,true])
  assert.equal(choices[1].selector,'其他')
  assert.deepEqual(choices[2].selector,rows[2])
  assert.deepEqual(windowChoices(rows,true)[1].selector,rows[1])
})

test('window-aware actions accept selectors, generic plugins still receive plain strings',()=>{
  const parameters={properties:{window_id:{type:'string'}},required:['window_id']}
  const args={window_id:{$window:{titleContains:'草稿',class:'Main',process:'editor.exe'}}}
  for(const group of ['input','desktop','vision','ocr','uia']){
    assert.equal(validateArgs({args},{group,parameters}),'')
    assert.ok(validateArgs({args:{window_id:{$window:{}}}},{group,parameters}))
  }
  assert.ok(validateArgs({args},{group:'external',parameters}))
  assert.equal(validateArgs({args:{window_id:'文档'}},{group:'external',parameters}),'')
  const action={enabled:true,inputs:[{name:'窗口',type:'window',required:true}]}
  assert.equal(actionIssue(action,{窗口:args.window_id}),'')
  assert.ok(actionIssue(action,{窗口:{$window:{process:''}}}))
})

test('locator previews and existence probes reject ambiguous condition formats',()=>{
  const windowTitle={class:'Main',titleContains:'文档'}
  const node={scope:'window',windowTitle,locators:[{type:'control',args:{name:'保存'}}]}
  assert.equal(targetIssue(node),'')
  assert.match(targetSummary(node),/文档.*Main.*保存/)
  assert.ok(targetIssue({...node,windowTitle:{}}))
  const spec={group:'desktop',rawName:'window_exists',parameters:{properties:{
    title:{type:'string'},titleContains:{type:'string'},class:{type:'string'},process:{type:'string'}
  }}}
  assert.equal(validateArgs({args:windowTitle},spec),'')
  assert.ok(validateArgs({args:{...windowTitle,title:'文档'}},spec))
  assert.ok(validateArgs({args:{}},spec))
})
