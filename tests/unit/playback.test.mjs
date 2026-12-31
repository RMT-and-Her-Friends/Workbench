import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {backgroundVariant} from '../../packs/macro/playback.js'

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
  for(const at_ms of [0,5000]){
    const click=convert([p,{...q,x:4,at_ms}])
    assert.equal(click.rawName,'click_window')
    assert.equal(click.args.hold_ms,at_ms)
  }
  assert.equal(convert([p,{...q,x:5}]).args.to_x,5)
  assert.equal(convert([p,{at_ms:10,action:'move',x:20,y:8},q]),undefined)
  assert.equal(convert([p,down,up,{...q,at_ms:950}]),undefined)
  assert.equal(convert([p,{...q,button:'right'}]),undefined)
  assert.equal(convert([p,{...q,x:undefined}]),undefined)
  assert.equal(convert([p,{...q,x:5,at_ms:0}]),undefined)
})
test('background clicks use the recorder drag threshold and retain the press point and hold',()=>{
  const cases=JSON.parse(readFileSync(new URL('../fixtures/pointer-gestures.json',import.meta.url),'utf8'))
  const x=20,y=10,button='left'
  const scope={window_id,mode:'background',backend:'window_message'}
  for(const {dx,dy,drag} of cases){
    const events=[{at_ms:0,action:'button_down',button,x,y},{at_ms:45,action:'button_up',button,x:x+dx,y:y+dy}]
    const raw=variant(0,{events}),copy=structuredClone(raw)
    const step=backgroundVariant(raw,tools).step
    assert.equal(step.rawName,drag?'drag_mouse':'click_window',JSON.stringify(events))
    assert.deepEqual(step.args,drag
      ?{...scope,button,from_x:x,from_y:y,to_x:x+dx,to_y:y+dy,duration_ms:45}
      :{...scope,button,x,y,hold_ms:45})
    assert.deepEqual(raw,copy)
  }
})
