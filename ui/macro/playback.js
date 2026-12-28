import {windowIssue} from './window.js'
import {currentDefinition,savedDefinition} from './tool-definition.js'

// Match recorder/track.rs. Each axis is measured from the press point.
const DRAG_THRESHOLD_PX=4
function reachedDragThreshold(origin,point){
  return Math.abs(point.x-origin.x)>=DRAG_THRESHOLD_PX||Math.abs(point.y-origin.y)>=DRAG_THRESHOLD_PX
}

// Only re-express fragments that an existing window-message action can
// reproduce. In particular never flatten simultaneous keys or curved drags.
function simpleTrack(events){
  if(!Array.isArray(events)||events[0]?.at_ms!==0)return
  const [a,b]=events
  if(events.length===1&&a.action==='move')return ['move_mouse',{x:a.x,y:a.y}]
  if(events.length===1&&a.action==='scroll')return ['scroll_mouse',{x:a.x,y:a.y,steps:a.steps,axis:a.axis??'vertical'}]
  if(events.length!==2||!Number.isInteger(b?.at_ms)||b.at_ms<0||b.at_ms>5000)return
  if(a.action==='key_down'&&b.action==='key_up'&&a.key===b.key&&!['Ctrl','Alt','Shift'].includes(a.key))
    return ['press_key',{key:a.key,hold_ms:b.at_ms}]
  if(a.action==='button_down'&&b.action==='button_up'&&a.button===b.button){
    if(![a.x,a.y,b.x,b.y].every(Number.isSafeInteger))return
    if(!reachedDragThreshold(a,b))return ['click_window',{x:a.x,y:a.y,button:a.button,hold_ms:b.at_ms}]
    if(b.at_ms)return ['drag_mouse',{button:a.button,from_x:a.x,from_y:a.y,to_x:b.x,to_y:b.y,duration_ms:b.at_ms}]
  }
}

// Produce new preview rows, never modify a recorded step or borrow its grant.
export function backgroundVariant(variant,tools){
  if(!variant)return
  const {step,source}=variant
  const {plugin,server,rawName,args}=step
  if(step.kind!=='tool'||windowIssue(args?.window_id?.$window))return
  const current=name=>tools.find(t=>!t.blocked&&t.plugin===plugin&&t.server===server&&t.rawName===name)
  const original=current(rawName)
  if(!original||!currentDefinition(step,original))return
  if(plugin==='rmt-uia'&&server==='uia'&&
      (source==='control'&&rawName==='invoke_control'||source==='text'&&rawName==='set_control_value'))
    return variant
  if(source!=='input'||plugin!=='rmt-input'||server!=='input')return
  const [name,params]=rawName==='input_track'?simpleTrack(args.events)??[]:[rawName,args]
  if(!['click_window','press_key','move_mouse','drag_mouse','scroll_mouse','type_text'].includes(name))return
  if(name==='move_mouse'&&(params.relative||params.duration_ms))return
  const spec=current(name)
  if(!spec?.parameters?.properties?.mode?.enum?.includes('background')||
     !spec.parameters.properties.backend?.enum?.includes('window_message'))return
  const next={...step,rawName:name,title:spec.title,definition:savedDefinition(spec),
    args:{...params,window_id:args.window_id,mode:'background',backend:'window_message'}}
  return {source,step:next,label:'后台 · '+spec.title}
}
