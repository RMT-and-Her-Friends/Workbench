import {stepTools,walkSteps} from './action-links.js'
import {bindingIssue,offlineForm,toolIdentity as identity} from './tool-definition.js'

// A package reference is only meaningful in an image slot. A matching string
// in notes, scripts, variable values or arbitrary nested JSON stays literal.
const prefix='/@rmt-package/'
const image=index=>prefix+(index+1)+'.png'

function dependencyCheck(inventory){
  const plugins=new Map(inventory?.plugins?.map(p=>[p.name,p]))
  const services=new Map(inventory?.servers?.map(s=>[s.id,s]))
  return (tool,spec)=>{
    const p=plugins.get(tool.plugin)
    const dependency={plugin:tool.plugin,server:tool.server,name:tool.rawName,
      displayName:p?.displayName,title:spec?.title||tool.title,changes:[]}
    function status(state,issue,reason){
      return {...dependency,state,issue,reason}
    }
    if(!p&&!spec)return inventory?.plugins?status('missing','未发现插件'):status('unknown','状态待核对')
    if(p?.compatible===false)return status('incompatible','插件不兼容',p.compatibilityError)
    if(p?.enabled===false)return status('disabled','插件已停用')
    if(spec?.blocked)return status('blocked','授权已禁止')
    // One plugin may expose several services. Only the one named by the
    // saved binding matters, including its external plugin namespace.
    const declared=p?.servers?.some(id=>(p.bundled||id===p.name?id:p.name+'/'+id)===tool.server)
    const service=services.get(tool.server)
    if(declared===false&&!spec)return status('unavailable','缺少服务')
    if(service?.online===false||declared&&inventory.servers&&!service)
      return status('offline','服务离线',service?.error)
    if(!spec)return service?.online?status('unavailable','缺少工具'):status('unknown','状态待核对')
    return status('ready','')
  }
}

export function inspectPackage(items,tools,inventory){
  const catalog=new Map(tools.map(t=>[identity(t),t]))
  const check=dependencyCheck(inventory)
  const images=new Map(),dependencies=new Map()
  let dynamic=0,triggers=0,steps=0,owner,location
  function slot(obj,key){
    const path=obj?.[key]
    if(path==null||path==='')return
    if(typeof path!=='string'){dynamic++;return}
    if(!images.has(path))images.set(path,[])
    images.get(path).push({obj,key,owner,location})
  }
  function need(tool,role){
    const name=identity(tool)
    const spec=catalog.get(name)
    if(!dependencies.has(name))dependencies.set(name,check(tool,spec))
    const dependency=dependencies.get(name)
    if(dependency.state==='ready'||dependency.state==='changed'){
      const issue=bindingIssue(tool,spec,role)
      if(issue){
        dependency.state='changed'
        dependency.issue=issue
        dependency.changes.push({owner,location,role,recorded:!!tool.definition})
      }
    }
    return spec
  }
  function scan(step,role){
    const spec=need(step,role)
    if(role==='implicit')return
    const a=step.args||{},fields=new Set()
    // 新提供方的表单只能解释已迁移的步骤，旧参数按保存时的声明读取。
    const form=offlineForm(step)??spec
    for(const [key,editor] of Object.entries(form?.macro?.editors??{}))if(editor==='image-picker')fields.add(key)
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
    if(!form)for(const [key,v] of Object.entries(a))if(typeof v==='string'&&v.startsWith(prefix))fields.add(key)
    for(const key of fields)if(Object.hasOwn(a,key))slot(a,key)
  }
  for(const item of items){
    if(item.kind!=='macro')continue
    owner=item.id
    for(const [index,rule] of (item.triggers??[]).entries()){
      triggers++
      location='触发器 '+(index+1)
      if(rule.node)stepTools(rule.node,scan,'probe')
    }
    walkSteps(item.steps,(n,order)=>{
      steps++
      location='步骤 '+order
      stepTools(n,scan)
      if(n.kind==='target')for(const locator of n.locators)
        if(locator.type==='image')slot(locator.args,'template_path')
    })
  }
  return {images,dependencies:[...dependencies.values()],dynamic,triggers,steps}
}

export function imageReplacement(library,tools,source,selected,path,linked=false){
  const draft=structuredClone(library)
  const refs=inspectPackage(draft.items,tools).images.get(source)
  if(!refs||!selected.size||!path)throw Error('请选择要更新的图片引用。')
  const owners=new Set()
  const indexes=linked?refs.keys():selected
  for(const index of indexes){
    const ref=refs[index]
    if(!ref)throw Error('图片引用已变化，请重新核对。')
    ref.obj[ref.key]=path
    owners.add(ref.owner)
  }
  return {draft,owners}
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
