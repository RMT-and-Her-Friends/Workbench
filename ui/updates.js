import {h} from './dom.js'
import {request,runtimeEvents} from './protocol.js'
import {find,role,detail} from './ai/controls.js'

const bytes=n=>n>=1048576?(n/1048576).toFixed(1)+' MiB':Math.ceil(n/1024)+' KiB'
const paragraph=(text,warning=false)=>h('p',warning?'update-warning':'',text)
const buttons=(...items)=>h('div','update-buttons',...items)
function runtimeLine(p){
  const node=p.runtime?.node
  if(!node)return null
  const needed='需要 Node.js '+node.required
  const reason=node.status==='missing'?'工作台的 PATH 中未找到 Node.js':
    node.status==='outdated'?'当前版本 '+node.version+' 不符合要求':
      node.status==='ok'?'已检测到 '+node.version:'无法确认版本'
  const hint=node.status==='ok'?'':'。请检查安装和 PATH 设置，修改 PATH 后需完全退出并重启工作台。'
  return h('small',node.status==='ok'?'':'update-warning',needed+' · '+reason+hint)
}
function serviceLines(p){
  if(!p.enabled)return []
  return (p.services||[]).map(s=>h('small',s.online?'':'update-warning',
    s.id+' · '+(s.online?(s.instance==='isolated'?'服务已就绪，按需启动':'服务已启动')+' · '+s.count+' 个工具':
      '服务未启动'+(s.error?' · '+s.error:''))))
}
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

let openUpdates,pluginReview
export async function openPluginUpdates(name){
  await openUpdates(name)
}
// Keep the compact tool menu quick for unused plugins. A disable that can
// interrupt work must go through the same review as a package update.
export function reviewDisable(name){
  const impact=pluginReview(name)
  if(impact&&!impact.macros.length&&!impact.running.length)return false
  openUpdates(name,true)
  return true
}

function impactView(impact){
  const section=h('section','update-impact')
  section.dataset.role='updates-impact'
  if(!impact){
    section.append(paragraph('当前无法读取宏库或工具列表，影响范围未知。',true))
    return section
  }
  const {running,macros}=impact
  const triggers=macros.reduce((n,m)=>n+m.triggers.length,0)
  section.append(h('strong','',`影响范围 · ${macros.length} 个宏 · ${triggers} 个触发器 · ${running.length} 个进行中任务`))
  for(const name of running)section.append(h('div','update-warning',name))
  for(const m of macros){
    const row=h('div','update-owner',h('bdi','',m.name))
    for(const t of m.triggers)row.append(h('div','update-trigger','触发器 · '+t))
    if(m.via.length)row.append(h('div','','调用 · '+m.via.join('、')))
    if(m.refs.length)row.append(h('small','',m.refs.join('，')))
    section.append(row)
  }
  return section
}

export function initUpdates({review,checkTools}){
  pluginReview=review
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
        p.compatibilityError?h('small','update-warning',p.compatibilityError):null,
        runtimeLine(p),...serviceLines(p),
        ...(p.warnings||[]).map(text=>h('small','update-warning',text))))
      row.dataset.plugin=p.name
      if(p.runtime||p.enabled&&(p.services?.length||p.warnings?.length)){
        const retry=action('recheck','重新检测',()=>run(async()=>{
          message('正在重新检测运行环境并刷新已启用的服务…')
          publish(await request('ai.refresh'))
          await load()
          const current=catalog.plugins.find(item=>item.name===p.name)
          if(!current)return message('未找到 '+p.name+'，请检查插件目录。',true)
          const failed=current.services?.some(s=>!s.online)
          const issue=current.enabled&&failed
          message(p.name+' 已重新检测。'+(issue?'有服务未启动，请查看插件提示。':''),issue)
          if(current.enabled)reportPlugin(p.name)
          else locate(p.name)
        }))
        retry.ariaLabel='重新检测 '+p.name
        retry.title='刷新插件目录，重新检测运行环境和已启用的服务'
        row.append(retry)
      }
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
  function confirm(label,lines,go,plugin){
    message('')
    const impact=plugin&&review(plugin)
    function proceed(){
      if(plugin&&JSON.stringify(review(plugin))!==JSON.stringify(impact)){
        confirm(label,lines,go,plugin)
        message('任务或宏引用已变化，请核对最新影响范围后再确认。',true)
        return
      }
      run(go)
    }
    body.replaceChildren(...lines,...(plugin?[impactView(impact)]:[]),
      buttons(action('back','取消',back),action('confirm',label,proceed,true)))
    dialog.scrollTop=0
  }
  function locate(name){
    const row=[...body.querySelectorAll('.update-row[data-plugin]')].find(r=>r.dataset.plugin===name)
    if(row){
      row.classList.add('update-target')
      row.scrollIntoView({block:'nearest'})
    }
    return row
  }
  function reportPlugin(name){
    const row=locate(name)
    const result=review(name)
    if(!result)return message('暂时无法核对宏引用，请稍后重试。',true)
    if(!row||!result.macros.length)return
    const {macros,issues,changes}=result
    const report=h('div','update-impact',h('strong','',
      `宏工具复检 · ${macros.length} 个关联宏 · ${issues.length} 处需核对 · ${changes.length} 处可迁移`))
    report.dataset.role='updates-report'
    for(const text of issues)report.append(h('div','update-warning',text))
    for(const text of changes)report.append(h('div','','兼容旧定义 · '+text))
    if(issues.length||changes.length){
      report.append(paragraph('未改写宏、触发器或授权。'))
      if(!find('#macro-pop[open]'))report.append(action('review','核对宏工具',()=>{
        dialog.close()
        checkTools(name)
      }))
    }
    row.after(report)
    report.scrollIntoView({block:'nearest'})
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
      ...(enable&&p.runtime?[runtimeLine(p)]:[]),
      paragraph(rollback?'将插件文件切换到 '+p.previousVersion+'，保留当前数据。回退后需重新启用。':
        enable?'启用后将信任整个目录。插件可随工作台启动，以当前用户权限运行本地程序。请先核对来源和目录内容。':
          '停用会中断该插件的服务。依赖它的任务和触发器可能停止，请确认相关任务已结束。',true)],async()=>{
      if(rollback)return apply('rollbackPlugin',{name:p.name,stamp:p.stamp})
      await toggle(p.name,p.stamp,enable)
      await load()
      message(p.name+(enable?' 已启用，服务状态见插件列表。':' 已停用。'))
      if(enable)reportPlugin(p.name)
      else locate(p.name)
    },enable?null:p.name)
  }
  async function apply(method,params){
    const data=await request('updates.'+method,params)
    if(data.catalog)publish(data.catalog)
    ticket=null
    await load()
    if(data.warning)return message(data.warning,true)
    if(kind==='plugin')locate(data.result.name)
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
    if(info.runtimeRequirement?.node)lines.push(paragraph('需要 Node.js '+info.runtimeRequirement.node+'，请安装后在插件列表中查看检测结果。'))
    if(info.enabled){
      lines.push(paragraph('请确认相关任务已结束。停用将中断该插件服务，再次检查后仍需确认更新。',true))
      return confirm('停用并重新检查',lines,async()=>{
        await toggle(info.name,info.installedStamp,false)
        await load()
        await preview(selected)
      },info.name)
    }
    confirm(from?'确认更新':'确认安装',lines,()=>apply('install',{ticket}),plugin&&from?info.name:null)
  }
  openUpdates=async(name,disable=false)=>{
    if(dialog.open||busy)return
    find('#tool-menu:popover-open')?.hidePopover()
    kind='plugin'
    catalog=null
    body.replaceChildren()
    dialog.showModal()
    const closed=new Promise(resolve=>dialog.addEventListener('close',resolve,{once:true}))
    await run(async()=>{
      await load()
      if(!name)return
      const entry=catalog.plugins.find(p=>p.name===name)
      if(disable&&entry?.enabled)confirmPlugin(entry,'disable')
      else if(!locate(name))message('未找到 '+name+'，请从可信来源选择对应的插件包。')
    })
    return closed
  }
  for(const t of tabs)role('updates-'+t).onclick=()=>{kind=t;run(load)}
  role('updates').onclick=role('plugin-packages').onclick=()=>openUpdates()
  file.onchange=()=>{const selected=file.files?.[0];if(selected)run(()=>preview(selected))}
  dialog.oncancel=e=>{if(busy)e.preventDefault()}
  close.onclick=()=>dialog.close()
  dialog.onclose=cancel
}
