import {h} from '../../sdk/core.js'
import {detail} from '../../sdk/workspace.js'
import {inspectPackage} from './package-resources.js'

function readPng(file){
  if(!file?.size||file.size>3*1024*1024)throw Error('请选择不超过 3 MiB 的 PNG。')
  return new Promise((resolve,reject)=>{
    const reader=new FileReader()
    reader.onload=()=>resolve(reader.result.slice(reader.result.indexOf(',')+1))
    reader.onerror=reader.onabort=()=>reject(Error('无法读取选中的图片。'))
    reader.readAsDataURL(file)
  })
}

export function imageVersions({library,tools,labels,inventory,prepare,apply,button}){
  const {images,dynamic}=inspectPackage(library.items,tools)
  if(!images.size)return null
  const panel=h('details','mp-section',h('summary','','固定或更新图片版本 · '+images.size+' 个路径'),
    h('p','','外部路径跟随原文件变化。建议用固定版本保存识别模板。选择相同图片可固定当前内容，选择其他图片可替换。只有勾选的位置使用新版本，原文件和以前的受管版本不改动。'))
  if(dynamic)panel.append(h('p','','另有 '+dynamic+' 处动态引用，未纳入。'))
  const select=h('select'),list=h('div','ma-selection'),file=h('input'),status=h('p','')
  select.ariaLabel='原图片路径'
  for(const path of images.keys())select.add(new Option(path,path))
  file.type='file'
  file.accept='image/png,.png'
  file.ariaLabel='选择要固定的 PNG'
  const share=h('input')
  share.type='checkbox'
  const link=h('label','',share,'建立共享版本，以后更新全部关联位置')
  let version,sequence=0,linked=false
  const selected=new Set(),groups=new Set()
  const confirm=button('macro-fixed-image','确认更新',()=>apply(select.value,new Set(selected),version,linked&&share.checked))
  function update(){
    confirm.textContent='确认更新 '+selected.size+' 处引用'
    confirm.disabled=!version||!selected.size||share.checked&&!linked&&selected.size<2
  }
  function reset(){
    sequence++
    version=null
    status.textContent=''
    update()
  }
  function show(){
    selected.clear()
    file.value=''
    reset()
    list.replaceChildren()
    linked=groups.has(select.value)
    share.checked=linked
    link.lastChild.textContent=linked?'更新此共享版本的全部引用（取消后可独立替换）':'建立共享版本，以后更新全部关联位置（至少两处）'
    images.get(select.value).forEach(({owner,location,key},index)=>{
      const check=h('input')
      check.type='checkbox'
      check.checked=check.disabled=linked
      if(linked)selected.add(index)
      check.onchange=()=>{
        if(check.checked)selected.add(index)
        else selected.delete(index)
        update()
      }
      list.append(h('label','',check,h('bdi','',labels.get(owner)+' · '+location+' · '+key)))
    })
  }
  share.onchange=()=>{
    reset()
    file.value=''
    if(linked){
      selected.clear()
      list.querySelectorAll('input').forEach((check,index)=>{
        check.disabled=check.checked=share.checked
        if(share.checked)selected.add(index)
      })
    }
    update()
  }
  select.onchange=show
  file.onchange=async()=>{
    reset()
    if(!file.files.length)return
    const seq=sequence
    status.textContent='正在校验图片…'
    try{
      const png=await readPng(file.files[0])
      if(seq!==sequence)return
      const result=await prepare(png,share.checked)
      if(seq!==sequence||!panel.isConnected)return
      version=result
      status.textContent='固定副本 '+result.bytes+' 字节 · 已用 '+result.used+' / '+result.limit+' 字节 · SHA-256 '+result.sha256
      update()
    }catch(error){if(seq===sequence)status.textContent=detail(error)}
  }
  const usage=h('p','','正在读取固定版本…')
  let loading=false
  panel.ontoggle=async()=>{
    if(!panel.open||loading)return
    loading=true
    try{
      const {used,limit,shared,usage:counts}=await inventory()
      for(const path of shared)groups.add(path)
      usage.textContent='受管图片已用 '+used+' / '+limit+' 字节'
      if(counts)usage.textContent+='。当前引用 '+counts.current+' 张。'+(counts.complete?
        '其余图片中，历史版本引用 '+counts.history+' 张，仅冲突草稿引用 '+counts.draft+' 张，未匹配静态路径 '+counts.unmatched+' 张。未匹配的图片也可能供动态路径或运行中任务使用。':
        '历史版本未能全部核对，保留所有图片。')
      show()
      panel.append(select,list,link,file,status,confirm)
    }catch(error){
      loading=false
      usage.textContent=detail(error)+' 请收起后重新打开。'
    }
  }
  panel.append(usage,h('p','','未建立共享关系的副本可独立替换。确认后相关宏的步骤撤销历史可能重置，已启用的规则将使用新图片。'))
  return panel
}
