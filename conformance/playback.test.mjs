import test from 'node:test'
import assert from 'node:assert/strict'
import {backgroundVariant} from '../ui/macro/playback.js'

const window_id={$window:{process:'edit.exe',titleContains:'草稿'}}
const tools=['input_track','press_key','click_window','drag_mouse','move_mouse','key_chord','scroll_mouse'].map(rawName=>({
  plugin:'rmt-input',server:'input',rawName,title:rawName,definition:'hash-'+rawName,
  parameters:{properties:{mode:{enum:['foreground','background']},backend:{enum:['auto','window_message']}}}
}))
const variant=(i,args)=>({source:'input',step:{...tools[i],kind:'tool',args:{window_id,mode:'foreground',...args}}})
test('background playback retains scoped window bindings and never changes the source',()=>{
  const raw=variant(1,{key:'F3',hold_ms:120})
  const copy=structuredClone(raw)
  assert.deepEqual(backgroundVariant(raw,tools).step.args,{key:'F3',hold_ms:120,mode:'background',backend:'window_message',window_id})
  assert.deepEqual(raw,copy)
  for(const v of [variant(5,{}),variant(1,{window_id:null}),variant(4,{relative:true}),{...raw,source:'plugin'},{...raw,source:'screen'}])
    assert.equal(backgroundVariant(v,tools),undefined)
  assert.equal(backgroundVariant(raw,[]),undefined)
  assert.equal(backgroundVariant({...raw,step:{...raw.step,definition:'old'}},tools),undefined)
})
test('only exactly representable tracks can become background actions',()=>{
  const down={at_ms:0,action:'key_down',key:'A'},up={at_ms:900,action:'key_up',key:'A'}
  const convert=events=>backgroundVariant(variant(0,{events}),tools)?.step
  const wheel=convert([{at_ms:0,action:'scroll',steps:-2,axis:'horizontal',x:40,y:20}])
  assert.equal(wheel.rawName,'scroll_mouse')
  assert.deepEqual(wheel.args,{steps:-2,axis:'horizontal',x:40,y:20,mode:'background',backend:'window_message',window_id})
  const key=convert([down,up])
  assert.equal(key.definition,'hash-press_key')
  assert.equal(key.args.hold_ms,900)
  assert.equal(convert([down,{...up,at_ms:5001}]),undefined)
  assert.equal(convert([down,{...down,key:'B'},up,{...up,key:'B'}]),undefined)
  const p={at_ms:0,action:'button_down',button:'left',x:1,y:2},q={...p,at_ms:80,action:'button_up'}
  assert.equal(convert([p,q]).rawName,'click_window')
  assert.equal(convert([p,{...q,x:5}]).args.to_x,5)
  assert.equal(convert([p,{at_ms:10,action:'move',x:20,y:8},q]),undefined)
})
