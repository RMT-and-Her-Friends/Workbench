import test from 'node:test'
import assert from 'node:assert/strict'
import {editSelection,presetGroups,toggleSelection} from '../packs/chat/tool-selection.js'

const catalog = [
  {group:'basic',name:'clock'},
  {group:'basic',name:'calculate'},
  {group:'files',name:'write',blocked:true},
  {group:'files',name:'read'},
  {group:'input',name:'record',macro:{macroOnly:true}},
  {group:'external',name:'demo__echo'},
  {group:'skill',name:'skill__demo'},
]

test('first click and clearing the last tool both return to the picker',()=>{
  assert.equal(toggleSelection({enabled:false,names:[]}),null)
  const cleared = editSelection(['clock'],['clock'],false)
  assert.deepEqual(cleared,{enabled:false,names:[]})
  assert.equal(toggleSelection(cleared),null)
})

test('switching off and back on restores only the previous choices',()=>{
  const previous = {enabled:true,names:['clock','demo__echo']}
  const off = toggleSelection(previous)
  assert.equal(off.enabled,false)
  assert.deepEqual(toggleSelection(off),previous)
  assert.equal(previous.enabled,true)
})

test('presets exclude blocked, macro-only, external and skill entries',()=>{
  const groups = presetGroups(catalog)
  assert.deepEqual([...groups],[['basic',['clock','calculate']],['files',['read']]])
  const names = [...groups.values()].flat()
  const selected = editSelection(['demo__echo','clock'],names,true)
  assert.deepEqual(selected.names,['demo__echo','clock','calculate','read'])
  assert.deepEqual(editSelection(selected.names,groups.get('basic'),false),
    {enabled:true,names:['demo__echo','read']})
  const refreshed = presetGroups([...catalog,{group:'files',name:'copy'}])
  assert.ok(refreshed.get('files').includes('copy'))
  assert.ok(!toggleSelection(toggleSelection(selected)).names.includes('copy'))
})
