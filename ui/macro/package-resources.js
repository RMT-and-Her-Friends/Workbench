import {walkSteps} from './action-links.js'
import {currentDefinition,sameDefinition} from './tool-definition.js'

// A package reference is only meaningful in an image slot. A matching string
// in notes, scripts, variable values or arbitrary nested JSON stays literal.
const prefix='/@rmt-package/'
const image=index=>prefix+(index+1)+'.png'
const identity=t=>JSON.stringify([t.plugin,t.server,t.rawName])
const builtIn=(server,rawName)=>({plugin:'rmt-'+server,server,rawName})

export function inspectPackage(items,tools,compatible=sameDefinition){
  const catalog=new Map(tools.map(t=>[identity(t),t]))
  const images=new Map(),dependencies=new Map()
  let dynamic=0,triggers=0,steps=0
  function slot(obj,key){
    const path=obj?.[key]
    if(path==null||path==='')return
    if(typeof path!=='string'){dynamic++;return}
    if(!images.has(path))images.set(path,[])
    images.get(path).push({obj,key})
  }
  function need(tool){
    const name=identity(tool)
    const spec=catalog.get(name)
    // Built-in locator dependencies have no saved node or argument list.
    let issue=!spec?'未安装或未启用':spec.blocked?'不可用':''
    if(!issue){
      const changed=tool.type==='plugin'?!currentDefinition(tool,spec):
        (tool.definition||tool.args&&spec.previousFields)&&!compatible(tool,spec)
      if(changed)issue='定义已变更'
    }
    if(!dependencies.has(name)||issue)dependencies.set(name,{plugin:tool.plugin,server:tool.server,name:tool.rawName,issue})
    return spec
  }
  function scan(step){
    const spec=need(step),a=step.args||{},fields=new Set()
    for(const [key,editor] of Object.entries(spec?.macro?.editors??{}))if(editor==='image-picker')fields.add(key)
    if(step.plugin==='rmt-vision'&&step.server==='vision'){
      fields.add('path')
      if(['find_image','find_scaled_image'].includes(step.rawName))fields.add('template_path')
      if(step.rawName==='find_images'){
        if(Array.isArray(a.template_paths))a.template_paths.forEach((_,i)=>slot(a.template_paths,i))
        else if(a.template_paths)dynamic++
      }
      if(step.rawName==='find_combination'&&Array.isArray(a.targets))
        for(const target of a.targets)if(target?.type==='image')slot(target,'template_path')
    }
    if(step.plugin==='rmt-ocr'&&step.server==='ocr')fields.add('path')
    // A missing extension cannot provide its editor hints on the receiving
    // machine. The reserved package URL still identifies a top-level field.
    if(!spec)for(const [key,v] of Object.entries(a))if(typeof v==='string'&&v.startsWith(prefix))fields.add(key)
    for(const key of fields)if(Object.hasOwn(a,key))slot(a,key)
  }
  for(const item of items){
    if(item.kind!=='macro')continue
    for(const rule of item.triggers??[]){
      triggers++
      if(rule.node)scan(rule.node)
    }
    walkSteps(item.steps,n=>{
      steps++
      if(n.kind==='tool'||n.kind==='flow')scan(n)
      if(n.probe)scan(n.probe)
      if(n.kind==='target')for(const locator of n.locators){
        const {type,args}=locator
        if(type==='plugin')scan(locator)
        if(type==='control'){
          need(builtIn('uia','find_control'))
          need(builtIn('uia','invoke_control'))
          continue
        }
        if(type==='image'){
          slot(args,'template_path')
          need(builtIn('vision',args.scales===undefined?'find_image':'find_scaled_image'))
        }
        if(type==='color')need(builtIn('vision','find_color_pattern'))
        if(type==='text')need(builtIn('ocr','find_text'))
        need(builtIn('input',n.scope==='desktop'?'screen_mouse':'click_window'))
      }
    })
  }
  return {images,dependencies:[...dependencies.values()],dynamic,triggers,steps}
}

export function packImages(data,tools,selected){
  const bundle=structuredClone(data)
  const {images}=inspectPackage(bundle.items,tools)
  if(selected.length>64||new Set(selected).size!==selected.length)throw new Error('可选择最多 64 张不同的图片。')
  for(const path of images.keys())if(path.startsWith(prefix))throw new Error('图片路径使用了宏包保留名称，请重新选择图片。')
  selected.forEach((path,i)=>{
    if(!images.has(path))throw new Error('图片引用已变化，请重新导出。')
    for(const {obj,key} of images.get(path))obj[key]=image(i)
  })
  return {bundle,images:selected}
}

export function checkImages(images,resources){
  if(!Array.isArray(resources)||resources.length>64)throw new Error('无效的图片清单，最多支持 64 张图片。')
  const refs=new Map(images)
  resources.forEach((r,i)=>{
    if(typeof r?.png!=='string'||!r.png.length||r.png.length>4194304||
       typeof r.sha256!=='string'||!/^[a-f0-9]{64}$/.test(r.sha256)||!refs.delete(image(i)))
      throw new Error('第 '+(i+1)+' 张图片无效或未被使用。请重新导出。')
  })
  for(const path of refs.keys())if(path.startsWith(prefix))throw new Error('宏包缺少引用的图片。')
  return [...refs.keys()]
}

export function unpackImages(items,tools,resources,paths){
  const copy=structuredClone(items)
  const {images}=inspectPackage(copy,tools)
  checkImages(images,resources)
  if(paths.length!==resources.length)throw new Error('图片数量不符，请重新打开宏包。')
  paths.forEach((path,i)=>{
    for(const {obj,key} of images.get(image(i)))obj[key]=path
  })
  return copy
}
