import {h} from './dom.js'
import {request,runtimeEvents} from './protocol.js'
import {find,role,detail} from './ai/controls.js'

const bytes=n=>n>=1048576?(n/1048576).toFixed(1)+' MiB':Math.ceil(n/1024)+' KiB'
const paragraph=(text,warning=false)=>h('p',warning?'update-warning':'',text)
const buttons=(...items)=>h('div','update-buttons',...items)
const action=(name,label,run,primary=false)=>{
  const button=h('button',primary?'primary':'',label)
  button.dataset.role='updates-'+name
  button.onclick=run
  return button
}
function chunk(blob){
  return new Promise((resolve,reject)=>{
    const reader=new FileReader()
    reader.onerror=reader.onabort=()=>reject(new Error('读取失败，请重新选择文件。'))
    reader.onload=()=>resolve(reader.result.split(',')[1])
    reader.readAsDataURL(blob)
  })
}

export function initUpdates(){
  const dialog=find('#updates'),body=find('.updates-body'),status=find('.updates-status')
  const file=role('updates-file'),close=role('updates-close')
  let kind='plugin',catalog,busy=false,ticket
  const tabs=['plugin','frontend']
  const message=(text,error=false)=>{
    status.dataset.error=String(error)
    status.textContent=text
  }
  function cancel(){
    if(ticket)request('updates.cancel',{ticket}).catch(()=>{})
    ticket=null
  }
  async function run(fn){
    if(busy)return
    busy=true
    body.inert=close.disabled=true
    for(const t of tabs)role('updates-'+t).disabled=true
    message('')
    try{await fn()}
    catch(error){
      cancel()
      if(catalog)render()
      else body.replaceChildren(action('retry','重新加载',()=>run(load)))
      message(error.code==='writeUnknown'?'未收到写入回执，请重新打开检查版本后再操作。':
        error.detail||error.message||detail(error),true)
    }finally{
      busy=false
      body.inert=close.disabled=false
      for(const t of tabs)role('updates-'+t).disabled=false
    }
  }
  async function load(){
    catalog=await request('updates.status')
    render()
  }
  function render(){
    cancel()
    for(const t of tabs)role('updates-'+t).ariaPressed=String(t===kind)
    file.accept=kind==='plugin'?'.zip,.rmtplugin':'.rmtui'
    const choose=action('choose',kind==='plugin'?'选择插件包':'选择界面包',()=>{
      file.value=''
      file.click()
    },true)
    const {ui,frontend,plugins}=catalog
    if(kind==='frontend'){
      const next=frontend.installedVersion
      const changed=(next||frontend.builtinVersion)!==ui.activeVersion||Boolean(next)===ui.builtin
      body.replaceChildren(h('div','update-row',h('div','',
        h('bdi','',(ui.builtin?'内置界面':'独立界面')+' · '+ui.activeVersion),
        h('small','','工作台 '+frontend.builtinVersion+' · '+(ui.trust?'已配置发布公钥':'未配置发布公钥'))),choose),
        paragraph('选择已签名的 .rmtui 文件。安装后请从托盘退出工作台，再重新启动。'),
        ...(changed?[paragraph('下次启动将使用'+(next?'界面 '+next:'内置界面')+'。')]:[]),
        ...(ui.trust?[]:[paragraph('请使用预置发布公钥的工作台，或由维护者在可信程序目录配置 rmt-release.pub 后重启。',true)]),
        paragraph(frontend.stateWarning||ui.warning||'',true),
        buttons(frontend.previousVersion?action('rollback-ui','回退到 '+frontend.previousVersion,
          ()=>confirmUI('rollbackUI','回退到界面 '+frontend.previousVersion)):null,
        (next||frontend.stateWarning||!ui.builtin)?action('reset-ui','恢复内置界面',
          ()=>confirmUI('resetUI','恢复内置界面')):null))
      choose.disabled=!ui.trust
      return
    }
    const list=h('div','update-list')
    for(const p of plugins.toSorted((a,b)=>Number(a.bundled)-Number(b.bundled))){
      const row=h('div','update-row',h('div','',h('bdi','',p.displayName||p.name),
        h('small','',[p.name,p.version,p.bundled?'预装':'社区',p.compatible===false?'不兼容':p.enabled?'已启用':'已停用'].filter(Boolean).join(' · ')),
        p.compatibilityError?h('small','update-warning',p.compatibilityError):null))
      row.dataset.plugin=p.name
      if(p.previousVersion){
        const back=action('rollback-plugin','回退到 '+p.previousVersion,()=>confirmPlugin(p,'rollback'))
        back.disabled=p.enabled
        if(p.enabled)back.title='请先停用此插件'
        row.append(back)
      }
      const toggle=action(p.enabled?'disable':'enable',p.enabled?'停用':p.bundled?'启用':'信任并启用',
        ()=>confirmPlugin(p,p.enabled?'disable':'enable'))
      toggle.disabled=!p.enabled&&p.compatible===false
      row.append(toggle)
      list.append(row)
    }
    body.replaceChildren(h('div','update-row',h('div','',h('bdi','','从本地文件安装或更新'),
      h('small','','社区插件使用 ZIP，预装插件使用已签名的 .rmtplugin。')),choose),
      paragraph('更新和回退前请先停用插件。保留上一版插件文件，插件数据不会回退。'),
      plugins.length?list:paragraph('尚未发现插件。'))
  }
  function back(){message('');render()}
  function confirm(label,lines,go){
    message('')
    body.replaceChildren(...lines,buttons(action('back','取消',back),action('confirm',label,()=>run(go),true)))
  }
  function confirmUI(method,title){
    confirm(title,[paragraph('下次启动将'+title+'。当前会话和宏不会被中断。')],async()=>{
      await request('updates.'+method)
      await load()
      message('已保存，请完全退出后重新启动工作台。')
    })
  }
  const publish=data=>runtimeEvents.dispatchEvent(new CustomEvent('ai.tools',{detail:data}))
  async function toggle(name,stamp,enabled){
    publish(await request('ai.plugin',{name,stamp,enabled}))
  }
  function confirmPlugin(p,operation){
    const enable=operation==='enable',rollback=operation==='rollback'
    const label=rollback?'确认回退':enable?p.bundled?'启用':'信任并启用':'停用'
    confirm(label,[h('bdi','',p.name+' · '+p.version),paragraph(p.path),
      paragraph(rollback?'将插件文件切换到 '+p.previousVersion+'，保留当前数据。回退后需重新启用。':
        enable?'启用后将信任整个目录。插件可随工作台启动，以当前用户权限运行本地程序。请先核对来源和目录内容。':
          '停用会中断该插件的服务。依赖它的任务和触发器可能停止，请确认相关任务已结束。',true)],async()=>{
      if(rollback)return apply('rollbackPlugin',{name:p.name,stamp:p.stamp})
      await toggle(p.name,p.stamp,enable)
      await load()
      message(p.name+(enable?' 已启用。':' 已停用。'))
    })
  }
  async function apply(method,params){
    const data=await request('updates.'+method,params)
    if(data.catalog)publish(data.catalog)
    ticket=null
    await load()
    if(data.warning)return message(data.warning,true)
    message(kind==='frontend'?'界面包已安装。请从托盘退出后重新启动工作台。':
      data.result.name+' '+data.result.version+' 已就绪。请核对后重新启用。')
  }
  async function preview(selected){
    cancel()
    const progress=h('progress','')
    progress.max=selected.size
    body.replaceChildren(paragraph('正在检查 '+selected.name+' …'),progress)
    const upload=await request('updates.begin',{kind,size:selected.size})
    ticket=upload.ticket
    for(let offset=0;offset<selected.size;offset+=upload.chunk){
      const data=await chunk(selected.slice(offset,offset+upload.chunk))
      progress.value=await request('updates.append',{ticket,offset,data})
    }
    const info=await request('updates.preview',{ticket})
    const plugin=kind==='plugin'
    const from=plugin?info.installedVersion:catalog.frontend.installedVersion||catalog.ui.activeVersion
    const title=plugin?info.displayName+' · '+info.name:'工作台界面'
    const signed=!plugin||info.signed
    const lines=[h('bdi','',title),paragraph((from?from+' → ':'')+info.version+' · '+info.files+' 个文件 · '+bytes(info.bytes||info.size)),
      paragraph(signed?'已通过发布签名验证。':'此插件未签名，请确认来源可信。',!signed),
      paragraph(plugin?'只安装文件，不自动启用。'+(from?'将备份当前插件，插件目录内自行添加的文件不会合并到新版。':''):
        '适用工作台 '+info.host+'。下次启动生效，未能启动时将恢复可用界面。'),
      h('code','update-hash','SHA-256 · '+info.sha256)]
    if(info.enabled){
      lines.push(paragraph('请确认相关任务已结束。停用将中断该插件服务，再次检查后仍需确认更新。',true))
      return confirm('停用并重新检查',lines,async()=>{
        await toggle(info.name,info.installedStamp,false)
        await load()
        await preview(selected)
      })
    }
    confirm(from?'确认更新':'确认安装',lines,()=>apply('install',{ticket}))
  }
  function open(){
    if(dialog.open||busy)return
    find('#tool-menu:popover-open')?.hidePopover()
    kind='plugin'
    catalog=null
    body.replaceChildren()
    dialog.showModal()
    run(load)
  }
  for(const t of tabs)role('updates-'+t).onclick=()=>{kind=t;run(load)}
  role('updates').onclick=role('plugin-packages').onclick=open
  file.onchange=()=>{const selected=file.files?.[0];if(selected)run(()=>preview(selected))}
  dialog.oncancel=e=>{if(busy)e.preventDefault()}
  close.onclick=()=>dialog.close()
  dialog.onclose=cancel
}
