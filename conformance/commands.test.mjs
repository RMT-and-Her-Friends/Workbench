import {workbenchKeys} from '../packs/workbench/keymap.js'
import test from 'node:test'
import assert from 'node:assert/strict'
import {createCommands as registry,shortcut as dispatch} from '../sdk/platform/commands.js'
import * as editorKeys from '../packs/macro/shortcuts.js'
import * as chatKeys from '../packs/chat/shortcuts.js'
const shortcut=(e,context)=>dispatch(e,context,workbenchKeys(context.macro?editorKeys:chatKeys).resolve)
function createCommands(){
  const commands=registry()
  commands.setKeymap(workbenchKeys(editorKeys))
  return commands
}

const ctrl={ctrlKey:true}
const editor={area:'editor',macro:true}
const enter={key:'Enter',...ctrl}
const esc={key:'Escape'}
const typing={...editor,editable:true}

test('commands belong to the original focus region, even with an active macro',()=>{
  for(const area of ['navigation','side','journal','launcher','modal','extension','library']){
    const context={area,macro:true,running:true}
    assert.notEqual(shortcut(enter,context),'macro.run')
    assert.notEqual(shortcut(esc,context),'macro.stop')
    assert.notEqual(shortcut({key:'Delete'},context),'batch.delete')
  }
  assert.equal(shortcut(enter,editor),'macro.run')
  assert.equal(shortcut(esc,{...editor,running:true}),'macro.stop')
  assert.equal(shortcut(esc,{area:'navigation',role:'search'}),'chat.leaveSearch')
  assert.equal(shortcut(esc,{...editor,running:true,overlay:true}),'side.close')
  assert.equal(shortcut(esc,{...editor,finding:true,selecting:true}),'steps.close')
  assert.equal(shortcut(esc,{...editor,selecting:true}),'batch.clear')
  assert.equal(shortcut(esc,{area:'journal'}),'journal.close')
  assert.equal(shortcut(esc,{area:'content'}),'chat.stop')
})

test('modified Enter cannot insert an action and start a run',()=>{
  const search={area:'side',macro:true,role:'macro-search',editable:true}
  assert.equal(shortcut(enter,search),undefined)
  assert.equal(shortcut({key:'Enter'},search),'actions.insert')
  assert.equal(shortcut(enter,{area:'steps',macro:true,role:'step-find'}),'steps.next')
  assert.equal(shortcut(enter,{area:'library',macro:true,role:'library-replace'}),'library.replaceOne')
  assert.equal(shortcut(enter,{area:'content',role:'composer'}),'chat.send')
  assert.equal(shortcut({key:'Enter',shiftKey:true},{area:'content',role:'composer'}),undefined)
  for(const option of ['altKey','isComposing','shiftKey','defaultPrevented']){
    assert.equal(shortcut({...enter,[option]:true},editor),undefined)
  }
  assert.equal(shortcut({...enter,keyCode:229},editor),undefined)
})

test('native text editing wins over step editing',()=>{
  for(const key of ['a','c','v','x','y','z','g']){
    assert.equal(shortcut({key,...ctrl},typing),undefined)
    assert.ok(shortcut({key,...ctrl},editor))
  }
  assert.equal(shortcut({key:'Delete'},typing),undefined)
  assert.equal(shortcut({key:'z',metaKey:true,shiftKey:true},editor),'macro.redo')
  assert.equal(shortcut({key:'c',...ctrl},{...editor,running:true}),undefined)
  assert.equal(shortcut({key:'h',...ctrl},typing),'steps.replace')
  assert.equal(shortcut({key:'H',...ctrl,shiftKey:true},typing),'library.replace')
})

test('local layers own their shortcuts and preserve native dialog actions',()=>{
  assert.equal(shortcut({key:'J',...ctrl},editor),'journal.toggle')
  for(const area of ['modal','launcher']){
    assert.equal(shortcut({key:'j',...ctrl},{area}),undefined)
    assert.equal(shortcut(esc,{area}),undefined)
  }
  assert.equal(shortcut({key:'L',...ctrl,shiftKey:true},{area:'launcher',macro:true}),'launcher.toggle')
  assert.equal(shortcut({key:'L',...ctrl,shiftKey:true},{area:'modal'}),undefined)
})

test('the button and keyboard use the same availability and command handler',()=>{
  let count=0
  const button={disabled:true,closest:()=>null}
  const commands=createCommands()
  commands.bind('macro.run',button,()=>count++)
  assert.throws(()=>commands.register('macro.run',()=>{}),/Duplicate/)
  const prevented=[]
  const event={...enter,preventDefault(){prevented.push('default')},stopPropagation(){prevented.push('bubble')}}
  commands.dispatch(event,editor)
  button.onclick()
  assert.equal(count,0)
  button.disabled=false
  button.onclick()
  commands.dispatch(event,editor)
  assert.equal(count,2)
  button.hidden=true
  commands.dispatch(event,editor)
  assert.equal(count,2)
  assert.deepEqual(prevented,['default','bubble','default','bubble','default','bubble'])
})

test('focus changes and held Escape cannot execute a second command',()=>{
  const commands=createCommands(),events=[]
  const context={area:'journal',macro:true,running:true}
  commands.register('journal.close',()=>{events.push('close');context.area='editor'})
  commands.register('macro.stop',()=>events.push('stop'))
  const press={...esc,preventDefault(){},stopPropagation(){}}
  commands.dispatch(press,context)
  commands.dispatch({...press,repeat:true},context)
  assert.deepEqual(events,['close'])
  commands.dispatch(press,context)
  assert.deepEqual(events,['close','stop'])
})

test('shell has no workspace key bindings and each plugin owns its own shortcuts',()=>{
  assert.equal(dispatch(enter,editor),undefined)
  assert.equal(dispatch({key:'n',...ctrl},editor,editorKeys.resolve),undefined)
  assert.equal(dispatch({key:'n',...ctrl},{area:'content'},chatKeys.resolve),'chat.new')
  assert.equal(dispatch(enter,editor,chatKeys.resolve),undefined)
})
