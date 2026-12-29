import test from 'node:test'
import assert from 'node:assert/strict'
import {editSelection,presetGroups,toggleSelection} from '../packs/chat/tool-selection.js'

const catalog = [
  {group:'basic',name:'clock'},
  {group:'basic',name:'calculate'},
  {group:'files',name:'write',blocked:true},
  {group:'files',name:'read'},
  {group:'input',name:'record',policyScopes:['recording']},
  {group:'external',name:'demo__echo'},
  {group:'skill',name:'skill__demo'},
]

test('an empty selection returns to the picker',()=>{
  const cleared = editSelection(['clock'],['clock'],false)
  assert.deepEqual(cleared,{enabled:false,names:[]})
  assert.equal(toggleSelection(cleared),null)
})

test('presets exclude restricted tools and toggling after refresh restores only previous choices',()=>{
  const groups = presetGroups(catalog)
  assert.deepEqual([...groups],[['basic',['clock','calculate']],['files',['read']]])
  const names = [...groups.values()].flat()
  const selected = editSelection(['demo__echo','clock'],names,true)
  const expected = {enabled:true,names:['demo__echo','clock','calculate','read']}
  assert.deepEqual(selected,expected)
  assert.deepEqual(editSelection(selected.names,groups.get('basic'),false),
    {enabled:true,names:['demo__echo','read']})
  const off = toggleSelection(selected)
  assert.equal(off.enabled,false)
  assert.equal(selected.enabled,true)
  const refreshed = presetGroups([...catalog,{group:'files',name:'copy'}])
  assert.ok(refreshed.get('files').includes('copy'))
  assert.deepEqual(toggleSelection(off),expected)
})
