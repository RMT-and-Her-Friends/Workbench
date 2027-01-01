import {publishCatalog,changePlugin,reviewPending} from '../../sdk/platform/plugin-runtime.js'
import {executionChoices} from '../../sdk/platform/workbench-state.js'
import {h} from '../../sdk/platform/dom.js'
import {request} from '../../sdk/platform/protocol.js'
import {describe,recoveryPlan,processImpact} from './views/service-health.js'
import {pendingUpdates,updateDiff,verifyUpdate,stopTask} from './views/plugin-update.js'
import {offersService,removalPlan,idleAfter,readyToRemove} from './views/plugin-removal.js'
import {drainPlan,waitPanel} from './views/service-drain.js'
import {find,role,detail} from './ui-controls.js'

const bytes=n=>n>=1048576?(n/1048576).toFixed(1)+' MiB':Math.ceil(n/1024)+' KiB'
const paragraph=(text,warning=false)=>h('p',warning?'update-warning':'',text)
const buttons=(...items)=>h('div','update-buttons',...items)
function platformLines(p){
  const current=p.platform, target=p.requires?.platform
  if(!current)return []
  const lines=[]
  if(target)lines.push(h('small','','目标 '+(target.os||'任意系统')+' · '+(target.arch||'任意架构')+
    '　当前 '+current.os+' · '+current.arch))
  if(target?.desktop?.length)lines.push(h('small','','必需桌面能力 '+target.desktop.join('、')))
  if(current.missingOptional?.length)lines.push(h('small','update-warning',
    '缺少可选桌面能力 '+current.missingOptional.join('、')+'。其余功能可用，请更换支持该能力的宿主后重新检测。'))
  return lines
}
function runtimeLine(p){
  const node=p.platform?.runtime?.node??p.runtime?.node
  if(!node)return null
  const needed='需要 Node.js '+node.required
  const reason=node.status==='missing'?'工作台的 PATH 中未找到 Node.js':
    node.status==='outdated'?'当前版本 '+node.version+' 不符合要求':
      node.status==='ok'?'已检测到 '+node.version:'无法确认版本'
  const hint=node.status==='ok'?'':'。'+p.name+' 依赖 Node.js 的脚本服务和工具无法启动。请检查安装和 PATH 设置，修改 PATH 后需完全退出并重启工作台。'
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
export async function reviewDisable(name){
  const impact=await pluginReview(name)
  if(unaffected(impact))return false
  openUpdates(name,true)
  return true
}

const serviceBusy=impact=>impact.services.some(s=>s.drain||s.calls||s.tasks.length)
const unaffected=impact=>impact&&!impact.items.length&&!impact.running.length&&impact.services.length<2&&!serviceBusy(impact)

function impactView(impact){
  const section=h('section','update-impact')
  section.dataset.role='updates-impact'
  if(!impact){
    section.append(paragraph('当前无法核对工作区或工具列表，影响范围未知。',true))
    return section
  }
  const {running,items,summaries,services}=impact
  const jobs=services.reduce((count,s)=>count+s.tasks.length,0)
  const summary=['影响范围',...summaries,running.length&&jobs?
    '工作区报告 '+running.length+' 项 · 服务登记 '+jobs+' 项（可能重叠）':`${jobs||running.length} 个进行中任务`]
  section.append(h('strong','',summary.join(' · ')))
  for(const {id,version,tasks,calls} of services){
    section.append(h('div','update-owner',id+' v'+version+' · '+tasks.length+' 个运行 · '+calls+' 个请求'))
    for(const task of tasks)section.append(h('div','update-warning',h('bdi','',task.name),' · 任务 ',h('bdi','',task.id)))
  }
  for(const name of running)section.append(h('div','update-warning',name))
  for(const item of items){
    const row=h('div','update-owner',h('bdi','',item.name))
    for(const text of item.notices??[])row.append(h('div','update-trigger',text))
    if(item.detail)row.append(h('div','',item.detail))
    if(item.references)row.append(h('small','',item.references))
    section.append(row)
  }
  return section
}

export function initUpdates({pluginsRuntime,review,checkTools,restart,notify}){
  pluginReview=review
  const dialog=find('#updates'),body=find('.updates-body'),status=find('.updates-status')
  const file=role('updates-file'),close=role('updates-close')
  let kind='plugin',catalog,busy=false,ticket,reservation,services=[]
  const tabs=['plugin','frontend','workbench']
  let config,feed={},section='installed',query='',background=false,prepared=null
  let autoProgress=''
  const origin={bundled:'官方预装',default:'随包安装',optional:'官方可选',community:'社区',local:'本地'}
  const scope=()=>kind==='plugin'?'plugins':kind
  const latest=()=>feed[scope()]||[]
  const available=r=>r?.available&&!r.problem
  const sourceName=()=>config.settings.source?'自定义源':config.test?'本机内测源':config.privateDraft?'GitHub 私有草稿':'GitHub Releases'
  const channelName=()=>config.settings.channel==='stable'?'稳定版':'测试版'
  function field(tag,name,label){
    const el=h(tag,'')
    el.dataset.role='updates-'+name
    el.ariaLabel=label
    return el
  }
  async function check(which=scope()){
    message('正在检查 '+sourceName()+' …')
    feed[which]=await request('updates.check',{scope:which})
    if(which==='plugins')role('updates').classList.toggle('upgrade-dot',pendingUpdates(feed.plugins).length>0)
    if(which==='workbench')role('software').classList.toggle('upgrade-dot',feed.workbench.some(available))
    message('')
  }
  function checkButton(){
    return action('check',kind==='plugin'?'刷新目录':'检查更新',()=>run(async()=>{
      await check()
      render()
      if(!latest().length)message('当前渠道尚未发布内容。')
      else if(kind!=='plugin'&&!latest().some(r=>r.available))message('当前已是最新版本。')
    }))
  }
  async function transfer(item,silent=false){
    if(!silent&&background)throw new Error('启动检查或下载正在进行，请稍后重试。')
    const bar=h('progress','')
    bar.max=item.size
    const label=h('small','','正在下载并校验…')
    if(!silent)body.replaceChildren(h('strong','',item.displayName+'  '+item.version),bar,label)
    const {ticket:id}=await request('updates.download',item)
    for(;;){
      await new Promise(resolve=>setTimeout(resolve,150))
      const state=await request('updates.progress',{ticket:id})
      if(state.done)return {id,info:state.info}
      bar.value=state.received
      label.textContent=bytes(state.received)+' / '+bytes(item.size)
      if(silent){
        autoProgress='正在后台下载 · '+label.textContent
        const line=body.querySelector('.release-progress')
        if(line)line.textContent=autoProgress
      }
    }
  }
  async function downloadHost(item,silent=false){
    const {id}=await transfer(item,silent)
    prepared={id,hash:item.sha256}
    if(!silent)ready(item)
  }
  function ready(item){
    confirm('退出并重启',[h('strong','','工作台 '+config.host+' → '+item.version),
      paragraph('下载和签名校验完成。将保存当前修改，备份被替换的文件并启动新版本。启动失败会自动恢复。'),
      paragraph('有任务运行时不会退出。请先结束正在运行的任务和插件操作。',true)],async()=>{
        const id=prepared.id
        if(!prepared.staged){
          await request('updates.prepare',{ticket:id})
          prepared.staged=true
        }
        message('正在保存并检查进行中的任务…')
        await restart(id)
      })
  }
  function releaseCard(){
    const item=latest()[0],host=kind==='workbench'
    const current=host?config.host:catalog.frontend.installedVersion||catalog.ui.activeVersion
    const downloaded=host&&item&&prepared?.hash===item.sha256
    const update=action('now',host?(downloaded?'重启安装':'立即更新'):'更新界面',()=>{
      if(host)return downloaded?ready(item):run(()=>downloadHost(item))
      run(async()=>{
        const {id,info}=await transfer(item)
        ticket=id
        confirm('确认安装',[paragraph('界面 '+current+' → '+info.version+' · 已验证发布签名'),
          paragraph('完全退出并重新启动后生效。')],()=>apply('install',{ticket}))
      })
    },true)
    const title=host?'若梦兔工作台':'工作台界面'
    const card=h('section','release-card',
      h('div','update-row',h('div','',h('small','',sourceName()+'  /  '+channelName()+' · '+config.settings.channel),
        h('strong','',title+'  '+current),
        h('small','',item?'最新版本 '+item.version+' · '+bytes(item.size)+(item.available?'':' · 无需更新'):'尚未获取最新版本')),checkButton()),
      item?h('div','release-notes',h('b','','更新内容'),paragraph(item.notes||'暂无发布说明'),item.problem?paragraph(item.problem,true):null):null,
      host?h('small','release-progress',autoProgress):null,
      available(item)?buttons(host?action('later','稍后提醒',()=>run(async()=>{
        config=await request('updates.settings',{defer:true})
        role('software').classList.remove('upgrade-dot')
        message('已暂停启动提醒 24 小时。可随时手动更新。')
      })):null,update):null)
    return card
  }
  function preferences(){
    const {settings:s,trust,test,defaultSource,result}=config
    const source=field('input','source','分发源')
    source.placeholder=defaultSource||'请配置内测地址'
    source.value=s.source
    const channel=field('select','channel','发布渠道')
    channel.append(new Option('稳定版 · stable','stable'),new Option('测试版 · beta','beta'))
    channel.value=s.channel
    function option(name,label,value){
      const input=field('input',name,label)
      input.type='checkbox'
      input.checked=value
      return [input,h('label','release-option',input,label)]
    }
    const [auto,a]=option('auto','启动时检查更新',s.autoCheck)
    const [download,d]=option('background','后台自动下载整包',s.autoDownload)
    auto.onchange=()=>{download.disabled=!auto.checked}
    auto.onchange()
    function save(reset=false){
      run(async()=>{
        if(background)throw new Error('正在检查或下载，请稍后重试。')
        config=await request('updates.settings',{...s,source:reset?'':source.value,channel:channel.value,
          autoCheck:auto.checked,autoDownload:download.checked&&auto.checked})
        feed={}
        prepared=null
        role('software').classList.remove('upgrade-dot')
        role('updates').classList.remove('upgrade-dot')
        render()
        message(reset?'已恢复默认源。':'设置已保存。')
      })
    }
    return h('div','release-settings',
      h('div','release-options',channel,a,d),
      h('label','release-source','分发源',source),
      h('small','',test?'仅供内测 · 使用隔离测试公钥和本机服务':
        config.localPackage?'本地版 · 请用整包升级。可选插件请在「插件 → 从本地安装」中选择 ZIP。':
        config.privateDraft?'签名内测 · '+config.privateDraft+' · 默认源需要 GitHub CLI 登录及草稿权限，仅提供 beta。':
        trust?'已配置官方发布公钥 · 软件、界面和插件共用此源':'未配置发布公钥，在线安装不可用。可继续从本地安装社区插件。'),
      buttons(action('default','恢复默认源',()=>save(true)),action('save','保存设置',()=>save(),true)),
      result?paragraph(result):null)
  }
  async function details(p,item){
    const data=item||p
    const requires=data.requires||{}
    body.replaceChildren(h('strong','',(data.displayName||data.name)+' · '+data.version),
      paragraph(data.name+' · '+origin[data.origin]),paragraph(p?.description||''),
      item?paragraph(item.notes):null,
      paragraph('适用宿主 '+(requires.host||'不限')+'\n所需能力 '+(requires.capabilities?.join('、')||'无额外声明')+
        '\n运行依赖 '+(requires.runtime?.node?'Node.js '+requires.runtime.node:'无额外声明')),
      ...platformLines(data),runtimeLine(data),
      ...(p?[paragraph(p.path),impactView(await review(p.name))]:[]),
      ...(item?[h('code','update-hash','SHA-256 · '+item.sha256),paragraph(item.problem||'',true)]:[]),
      buttons(action('back','返回',back),available(item)?installButton(item,p):null))
  }
  const installButton=(item,p)=>action('online',p?'更新':'安装',()=>run(()=>reviewOnline([item])),true)
  function state(p,service){
    if(p.compatible===false)return '不兼容'
    if(!p.enabled)return p.pendingReview?'待确认':'保持停用'
    if(!service)return pluginsRuntime?.activationStatus?.(p.name)?.active?'已激活':'已安装但未就绪'
    const entry=services.find(s=>s.plugin===p.name&&s.stamp===p.stamp&&s.name===service)
    if(entry?.health.status==='dormant')return '已启用，按需启动'
    return ['available','busy'].includes(entry?.health.status)?'已激活':'已安装但未就绪'
  }
  function dependencyLines(p){
    const lines=[]
    const needs=p.installScope?.needs??Object.entries(p.uiUses||{}).map(([service,version])=>({service,version}))
    for(const need of needs){
      const {service:id,version,channel,publisher,contractId,required}=need
      const binding=p.serviceRequirements?.find(n=>n.service===id&&(n.channel??null)===channel)
      const scope=channel?'服务 '+channel:'界面'
      const line=h('small','',scope+' · '+(required?'必需':'可选')+' · '+id+' v'+version+
        (publisher?' · '+publisher+' / '+contractId:''))
      let found=false
      for(const other of p.stamp?catalog.plugins:[p,...catalog.plugins.filter(x=>x.name!==p.name)]){
        const native=offersService(other.installScope,need)
        if(!native&&(need.native||other.name===p.name||other.uiProvides?.[id]!==version))continue
        found=true
        const own=other.name===p.name
        const status=own&&!p.stamp?'安装后按需选择':state(other,native?id:null)
        const selected=binding?.selected?.plugin===other.name&&binding.selected.stamp===other.stamp
        line.append(h('bdi','', ' · '+(own?'同包':origin[other.origin]||'本地')+' '+other.name+' '+other.version+' · '+status+(selected?' · 已绑定':'')))
        if(!own&&p.stamp)line.append(action('locate-provider','查看 '+other.name,()=>{
          section='installed'
          query=''
          render()
          locate(other.name)
        }))
      }
      if(!found){
        line.className='update-warning'
        line.append(' · 缺少匹配的提供方。'+(required?p.name+' 的'+scope+'依赖此服务，相关功能不可用。':'独立功能仍可使用。'))
        if(p.stamp)line.append(action('choose-provider','从本地安装',()=>role('updates-choose').click()))
        else line.append('请在插件管理中从本地安装。')
      }
      if(publisher&&!binding?.choices.some(c=>c.plugin===binding.selected?.plugin&&c.stamp===binding.selected.stamp))
        line.append(' 请在安装后停用状态下选择提供方，不会自动切换。')
      lines.push(line)
    }
    return lines
  }
  function disclosures(info){
    const scope=h('section','update-impact',h('strong','','运行方式、贡献与权限'))
    scope.dataset.role='updates-disclosures'
    for(const text of info.disclosures||['此宿主不提供完整安装预览，请更新宿主后核对权限。'])
      scope.append(h('div','',text))
    scope.append(...dependencyLines(info))
    if(info.installScope?.mixed||info.installScope?.shared)
      scope.append(paragraph('整包安装。申请启用后另选贡献，未选择的部分保持停用。'))
    return scope
  }
  function trustOption(lines){
    const box=field('input','trust','安装后信任并启用')
    box.type='checkbox'
    lines.push(h('label','update-trust',box,'安装后申请启用，须在宿主窗口另行确认。未勾选或取消启用时只安装文件，保持停用。'))
    return box
  }
  async function enableInstalled(data){
    const {name,stamp}=data.result
    const installed=data.catalog?.plugins.find(p=>p.name===name&&p.stamp===stamp)
    if(!stamp||!installed)
      throw new Error('文件已安装，插件来源变化，未启用。请重新检查。')
    // Installing a shared runtime cannot authorize its entire capability table.
    if(installed.runtimeService&&(installed.frontend||installed.runtimeService.channels))return false
    await toggle(name,stamp,true)
    return true
  }
  async function prepareUpdate(info,waitId){
    const preview=()=>request('updates.preview',{ticket})
    verifyUpdate(info,await preview(),info.enabled)
    if(!info.enabled)return
    await toggle(info.name,info.installedStamp,false,undefined,waitId)
    verifyUpdate(info,await preview(),false)
  }
  async function reviewUpdate(p,info,lines){
    if(!p||info.installedStamp!==p.stamp||info.enabled!==p.enabled)
      throw Error('安装状态已变化，请刷新后重新核对。')
    const trust=trustOption(lines)
    const providers=await request('services.list',{reviewPlugin:p.name})
    const plan=drainPlan(providers.filter(s=>s.plugin===p.name&&s.stamp===p.stamp))
    const impact=await review(p.name)
    const active=impact&&(impact.running.length||serviceBusy(impact))
    const blocked=!impact||plan?.waitId||active&&!plan
    const waiting=active&&!blocked
    const note=!impact?'影响范围未知，请刷新后重新核对。':
      plan?.waitId?'已有停用等待，请先在已安装列表处理。':
      blocked?'当前无法暂停接收新工作。请先在原工作区结束关联任务，再重新核对。':
      waiting?'开始等待将暂停此插件接收新工作。可以停止在途任务或取消更新，收尾后需再次确认。':
      info.enabled?'确认后先停用原安装，再替换文件。':'原安装已停用，默认保持停用。'
    const install=async id=>{
      await prepareUpdate(info,id)
      section='installed'
      query=''
      await apply('install',{ticket},trust.checked)
    }
    async function begin(){
      verifyUpdate(info,await request('updates.preview',{ticket}),true)
      const {waitId}=await plan.begin()
      const update={
        version:info.version,
        stop:taskId=>run(async()=>{
          try{
            const sent=await stopTask(request,await plan.read(waitId),taskId)
            message(sent?'已发送停止请求，仍需等待任务收尾。':'停止未确认，请核对任务状态。',!sent)
          }catch{message('停止结果未知，请核对任务状态。',true)}
        }),
        finish:()=>run(async()=>{
          const snapshot=await plan.read(waitId)
          const current=await review(p.name)
          if(!current||current.running.length||current.services.some(s=>s.tasks.length||s.calls)||
            snapshot.blocked||!['ready','closed'].includes(snapshot.phase))
            return message('仍有工作未结束或无法确认收尾，请继续等待并核对。',true)
          const closed=snapshot.phase==='closed'
          body.replaceChildren(...lines,impactView(current),
            paragraph(closed?'原进程已退出，未确认的任务按中断或结果未知处理，请另行核对写入。':'已有工作已收尾，确认后替换文件。',closed),
            buttons(action('back','返回等待',()=>run(()=>showDrain(p,plan,waitId,update))),
              action('confirm','确认更新',()=>run(async()=>{
                const latest=await plan.read(waitId)
                if(latest.blocked||latest.phase!==snapshot.phase||JSON.stringify(await review(p.name))!==JSON.stringify(current))
                  return message('影响范围发生变化，请返回等待重新核对。',true)
                await install(waitId)
              }),true)))
          dialog.scrollTop=0
        })
      }
      await showDrain(p,plan,waitId,update)
    }
    body.replaceChildren(...lines,impactView(impact),paragraph(note,!!blocked),
      buttons(action('back','取消更新',back),blocked?null:action('confirm',waiting?'开始等待':'确认更新',()=>run(async()=>{
        if(JSON.stringify(await review(p.name))!==JSON.stringify(impact))
          throw Error('关联任务或工作区引用有变化，请重新核对。')
        if(waiting)await begin()
        else await install()
      }),true)))
    dialog.scrollTop=0
  }
  async function reviewOnline(items){
    const entries=await Promise.all(items.map(async item=>({item,p:catalog.plugins.find(p=>p.name===item.name),impact:await review(item.name)})))
    const lines=[paragraph('通过目录签名和包校验后再安装。更新时会停用相关插件并保留上一版。默认仅安装文件。')]
    // The host retains one verified upload. Reuse the last one and check
    // earlier packages against the reviewed bytes before stopping anything.
    for(const entry of entries.toReversed()){
      if(ticket)cancel()
      const {id,info}=await transfer(entry.item)
      ticket=id
      entry.info=info
    }
    for(const {p,item,impact,info} of entries){
      lines.push(h('strong','',item.displayName+' · '+item.name+' · '+(p?p.version+' → ':'')+item.version),
        paragraph(sourceName()+' · '+origin[item.origin]+' · '+bytes(item.size)+' · '+item.notes),
        paragraph(info.signed?'发布签名已验证。':'社区 ZIP 已核对目录摘要，未获官方插件签名。',!info.signed),
        h('code','update-hash','SHA-256 · '+info.sha256),disclosures(info),...platformLines(info))
      if(p){
        lines.push(updateDiff(info,origin[p.origin]||p.origin,sourceName()+' · '+origin[item.origin]))
        if(entries.length===1)return reviewUpdate(p,info,lines)
        lines.push(impactView(impact))
        if(!impact||impact.running.length||serviceBusy(impact))
          lines.push(paragraph('请单独核对 '+p.name+' 的在途工作。批量更新将跳过此项。',true),installButton(item,p))
      }
    }
    const trust=trustOption(lines)
    confirm(entries.some(e=>e.p)?'确认更新':'确认安装',lines,async()=>{
      const done=[],failed=[],pending=[]
      for(const {item,p,impact,info:reviewed} of entries){
        try{
          let info=reviewed
          if(!ticket){
            const download=await transfer(item)
            ticket=download.id
            info=download.info
            if(info.sha256!==reviewed.sha256)throw new Error('下载内容已变化，请重新核对。')
          }
          if((info.installedStamp||null)!==(p?.stamp||null))throw new Error('安装状态已改变，请刷新')
          if(p)verifyUpdate(reviewed,info,p.enabled)
          if(p){
            const current=await review(p.name)
            if(!current||current.running.length||serviceBusy(current)||JSON.stringify(current)!==JSON.stringify(impact))throw new Error('关联任务或工作区引用有变化，请结束任务并重新核对')
            await prepareUpdate(info)
          }
          const data=await request('updates.install',{ticket})
          ticket=null
          if(data.catalog)publishCatalog(data.catalog)
          if(data.warning)throw new Error(data.warning)
          if(trust.checked&&!await enableInstalled(data))pending.push(item.name)
          else done.push(item.name)
          item.available=false
        }catch(e){
          cancel()
          failed.push(item.name+' · '+(e.detail||e.message))
        }
      }
      section='installed'
      query=''
      role('updates').classList.toggle('upgrade-dot',pendingUpdates(feed.plugins).length>0)
      if(failed.length)delete feed.plugins
      await load()
      if(pending.length||done.length)locate(pending[0]??done[0])
      if(pending.length===1&&!failed.length)await confirmPlugin(catalog.plugins.find(p=>p.name===pending[0]),'enable')
      message([done.length?'已安装 '+done.join('、')+(trust.checked?'，已启用。':'，尚未启用。'):'',
        pending.length?'已安装 '+pending.join('、')+'，请逐项选择要启用的服务能力。':'',...failed].filter(Boolean).join('\n'),!!failed.length)
    })
  }
  function dependencySummary(plan){
    const view=h('section','update-impact',h('strong','','依赖与引用'))
    view.dataset.role='updates-dependency-summary'
    if(plan.unknown){
      view.append(paragraph('无法完整核对安装声明或服务绑定。请先检查插件目录和绑定记录。',true))
      return view
    }
    const names=items=>items.map(p=>p.name+(p.enabled?'':'（已停用）')).join('、')
    if(plan.consumers.length)
      view.append(paragraph(names(plan.consumers)+' 仍引用此插件，卸载后相关功能可能不可用。',true))
    for(const d of plan.dependencies){
      const note=d.users.length?'仍被 '+names(d.users)+' 引用':
        d.bundled?'预装插件，保留原安装':'卸载后将闲置，可另行管理'
      view.append(h('div','update-owner',h('bdi','',d.name+' '+d.version),' · '+note))
    }
    if(!plan.consumers.length&&!plan.dependencies.length)view.append(paragraph('未发现其他插件的服务引用。'))
    return view
  }
  function offerCleanup(plan){
    const idle=idleAfter(catalog.plugins,plan)
    if(!idle.length)return
    const view=h('section','update-impact',h('strong','','闲置依赖'),
      paragraph('下列插件已没有其他插件引用，仍可单独使用。保留会维持当前启停状态。'))
    view.dataset.role='updates-dependency-summary'
    for(const p of idle){
      const manage=action('manage-dependency',p.enabled?'查看并管理':'核对卸载',()=>run(async()=>{
        await load()
        const current=idleAfter(catalog.plugins,plan).find(d=>d.name===p.name)
        if(!current)return message('依赖或安装状态已变化，已保留该插件。',true)
        if(!current.enabled)return removePlugin(current)
        locate(current.name)
        message(current.name+' 仍已启用。如需卸载，请先结束任务并停用插件。')
      }))
      view.append(h('div','update-row',h('div','',h('bdi','',p.name+' '+p.version),
        h('small','',p.enabled?'已启用':'已停用')),manage))
    }
    view.append(buttons(action('keep-dependencies','全部保留',()=>{
      render()
      message('已保留依赖，启停状态不变。')
    },true)))
    body.prepend(view)
  }
  async function removePlugin(p){
    const inspect=async()=>{
      const {plugins}=await request('updates.status')
      return {plan:removalPlan(plugins,p),impact:await review(p.name)}
    }
    const before=await inspect()
    const {plan,impact}=before
    const proceed=async()=>{
      const latest=await inspect()
      if(!readyToRemove(latest.impact)||JSON.stringify(before)!==JSON.stringify(latest)){
        await removePlugin(p)
        return message('任务或引用已变化，请重新核对。',true)
      }
      const data=await request('updates.uninstall',{name:p.name,stamp:p.stamp})
      if(data.catalog)publishCatalog(data.catalog)
      delete feed.plugins
      section='installed'
      query=''
      await load()
      if(!data.warning&&!catalog.plugins.some(item=>item.name===p.name))offerCleanup(plan)
      dialog.scrollTop=0
      message(data.warning||'已卸载 '+p.name+'，私有资料已保留。文件副本位于 '+data.result.backup,!!data.warning)
    }
    const ready=readyToRemove(impact)
    body.replaceChildren(h('strong','',p.displayName+' · '+p.name+' '+p.version),
      paragraph('只移出此插件，保留文件副本、私有资料和所有依赖。永久清除需在「管理私有资料」中单独确认。'),
      dependencySummary(plan),impactView(impact),
      buttons(action('back','取消',back),ready?action('confirm','确认卸载',()=>run(proceed),true):
        action('retry','重新核对',()=>run(()=>removePlugin(p)))))
    if(!ready)message('尚未确认任务和服务已结束，请先核对运行状态。',true)
    dialog.scrollTop=0
  }

  const message=(text,error=false)=>{
    status.dataset.error=String(error)
    status.textContent=text
  }
  function cancel(){
    reservation?.cancel().catch(()=>{})
    reservation=null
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
      // A failed install may have already entered a wait or disabled the old
      // revision. Do not present the cached pre-update state as the outcome.
      const refresh=ticket&&kind==='plugin'
      cancel()
      if(refresh){
        section='installed'
        try{await load()}catch{catalog=null}
      }else if(catalog)render()
      if(!catalog)body.replaceChildren(action('retry','重新加载',()=>run(load)))
      message(error.code==='writeUnknown'?'未收到操作回执，请重新打开核对当前状态后再操作。':
        error.detail||error.message||detail(error),true)
    }finally{
      busy=false
      body.inert=close.disabled=false
      for(const t of tabs)role('updates-'+t).disabled=false
    }
  }
  async function load(){
    config=await request('updates.settings')
    catalog=await request('updates.status')
    services=kind==='plugin'?await request('services.list'):[]
    render()
  }
  async function refreshService(name){
    services=await request('services.list')
    render()
    locate(name)
  }
  function selectProvider(client,need,provider){
    return run(async()=>{
      const selection={consumer:client.name,stamp:client.stamp,service:need.service,
        previous:need.selected,provider:provider&&{plugin:provider.plugin,stamp:provider.stamp}}
      if(need.channel)selection.channel=need.channel
      publishCatalog(await request('services.bind',selection))
      await pluginsRuntime.ready()
      await load()
      locate(client.name)
      message((provider?'已选择 '+provider.plugin:'已解除选择')+'。'+client.name+' 仍已停用。')
    })
  }
  async function showPrivateData(){
    const ledger=pluginsRuntime.privateData
    const {items,unavailable}=await ledger.list()
    const list=h('div','update-list')
    for(const item of items){
      const pending=item.last&&item.last.state!=='complete'
      const source=!item.installed?'已卸载':item.current?'当前安装':'其他安装'
      const status=pending?'待继续清理':item.exists?'留存中':'已清除'
      const kind=item.sourceKind==='distribution'?'发行资料':item.sourceKind==='copy'?'独立副本':''
      const target=[source,kind,status,'资料归属 '+item.owner].filter(Boolean).join(' · ')
      const row=h('div','update-row',h('div','',h('bdi','',item.name),h('small','',target),
        item.last?h('small','', (pending?'已提交':'上次已清除')+' · '+item.last.files+' 个文件 · '+item.last.bytes+' 字节 · 回执 '+item.last.operation):null,
        item.enabled&&item.exists?h('small','','请先停用插件。'):null))
      row.dataset.store=item.name
      row.dataset.owner=item.owner
      row.dataset.state=pending?'pending':item.exists?'retained':'cleared'
      if(!item.enabled&&(item.exists||pending)){
        const remove=action(pending?'resume-erase':'erase',pending?'继续清理':'核对并清除',()=>run(async()=>{
          message(pending?'正在按原回执继续清理…':'正在核对文件，请在本机确认窗口检查清除范围…')
          const result=await (pending?ledger.resume(item):ledger.clear(item))
          let stale=false
          if(result.state==='complete'&&item.current){
            try{publishCatalog(await request('plugins.refresh'))}
            catch{stale=true}
          }
          await showPrivateData()
          if(result.state!=='complete')return message('仍有资料待清理。请检查磁盘或文件占用，再按原回执继续。',true)
          message(item.name+' 的这份私有资料已清除。回执 '+result.operation+(stale?'。插件状态未刷新，请重新扫描后再启用。':''),stale)
        }))
        remove.ariaLabel=(pending?'继续清理 ':'核对并清除 ')+item.name+' '+item.owner.slice(0,12)
        row.append(remove)
      }
      list.append(row)
    }
    if(!items.length)list.append(paragraph('没有留存的插件私有资料。'))
    if(unavailable)list.append(paragraph(unavailable+' 处资料无法核实，已保留原件。',true))
    body.replaceChildren(h('strong','','插件私有资料'),
      paragraph('按安装来源分别管理。清除会移除所选资料中的草稿、配置、工具和服务数据，保留独立导出和其他来源的资料。确认后无法撤销。',true),
      list,buttons(action('back','返回',()=>run(load)),action('refresh-stores','刷新',()=>run(showPrivateData))))
  }
  async function showRetained(plugin){
    const {offers,unavailable}=await pluginsRuntime.retained(plugin)
    const list=h('div','update-list')
    for(const offer of offers){
      const origin='其他安装 · '+offer.source.slice(0,12)
      const counts='工作区存储 '+offer.storage+' 项 · 配置 '+offer.configuration+' 项'
      const row=h('div','update-row',h('div','',h('bdi','',origin),
        h('small','',counts),h('small','','资料指纹 '+offer.fingerprint)),
        action('transfer','核对并迁入',()=>run(async()=>{
          const done=await offer.apply()
          render()
          locate(plugin.name)
          message('已迁入 '+(done.storage+done.configuration)+' 项。原件已保留，插件仍处于停用状态。')
        })))
      row.dataset.origin=offer.source
      list.append(row)
    }
    if(!offers.length)list.append(paragraph('没有可补充的资料。'))
    if(unavailable)list.append(paragraph(unavailable+' 份资料无法核实，已保留原件。',true))
    body.replaceChildren(h('strong','',plugin.name+' · 迁入留存资料'),
      paragraph('仅补充当前安装缺少的项目。迁入后，此插件可读取原来的草稿和个人设置。请核对来源和目标。',true),
      list,buttons(action('back','返回',back)))
    dialog.scrollTop=0
  }
  function showProviders(client){
    message('')
    const list=h('div','update-list')
    for(const need of client.serviceRequirements){
      const {service,version,publisher,contractId,required,choices,selected}=need
      const current=p=>p.plugin===selected?.plugin&&p.stamp===selected.stamp
      const available=choices.some(current)
      const line=selected?'已选 '+selected.plugin+' · '+selected.stamp.slice(0,12)+
        (available?'':'（原安装不可用，未改用其他提供方）'):'尚未选择'
      const clear=selected&&!client.enabled?action('unbind','解除选择',()=>selectProvider(client,need,null)):null
      const title=need.channel?'服务 '+need.channel+' 使用 '+service:service
      const scope=need.channel?h('small','','允许 '+need.operations.join('、')+'　权限 '+need.permissions.join('、')):null
      const header=h('div','update-row',h('div','',h('strong','',title+' v'+version+' · '+(required?'必需':'可选')),
        h('small','',publisher+' / '+contractId),scope,h('small',available?'':'update-warning',line)),clear)
      header.dataset.service=service
      if(need.channel)header.dataset.channel=need.channel
      list.append(header)
      if(!choices.length)list.append(paragraph('没有可选择的实现。请先启用提供相应契约且满足方法权限的插件。'))
      for(const p of choices){
        const choose=action('bind',current(p)?'已选择':'选择',()=>selectProvider(client,need,p))
        choose.disabled=client.enabled||current(p)
        choose.ariaLabel=(current(p)?'已选择 ':'为 '+title+' 选择 ')+p.plugin
        const row=h('div','update-row',h('div','',h('bdi','',p.plugin+' · '+p.version),
          h('small','',p.stamp)),choose)
        row.dataset.service=service
        if(need.channel)row.dataset.channel=need.channel
        row.dataset.candidate=p.plugin
        list.append(row)
      }
    }
    body.replaceChildren(h('strong','',client.name+' · 服务提供方'),
      paragraph(client.enabled?'请先停用此消费方，再更改选择。':'按服务选择安装。更换后需要重新启用消费方。'),
      paragraph('以下候选按清单和方法权限列出。实际注册将在连接时核验。更换提供方不会转移数据或授权。'),
      list,buttons(action('back','返回',()=>{back();locate(client.name)})))
    dialog.scrollTop=0
  }
  function drainButton(p,group){
    const plan=drainPlan(group)
    if(!plan)return
    if(plan.waitId)return action('drain-view','查看等待',()=>run(()=>showDrain(p,plan,plan.waitId)))
    return action('drain','等待停用',()=>confirm('开始等待',[
      h('strong','','等待停用 · '+p.name+' · '+p.version),
      paragraph('暂停此插件接收新工作，已有任务可继续执行。等待期间可以取消，超时后由你决定是否强制结束。')
    ],async()=>{
      const {waitId}=await plan.begin()
      services=await request('services.list')
      await showDrain(p,plan,waitId)
    },p.name))
  }
  async function showDrain(p,plan,id,update){
    const title=()=>h('strong','',(update?'等待更新 · ':'等待停用 · ')+p.name+' · '+p.version+(update?' → '+update.version:''))
    const refresh=()=>run(()=>refreshService(p.name))
    const show=()=>showDrain(p,plan,id,update)
    const panel=await waitPanel({
      update,
      plan,id,title:title(),action,back:refresh,visible:node=>dialog.open&&body.contains(node),
      cancel:()=>run(async()=>{
        await plan.cancel(id)
        await load()
        locate(p.name)
        message(update?'已取消更新，原安装未替换。':'已取消本次等待，插件仍保持启用。')
      }),
      extend:()=>run(async()=>{
        await plan.extend(id)
        await show()
      }),
      force:()=>run(async()=>{
        reservation=await plan.prepare(id)
        const current=reservation
        body.replaceChildren(title(),processImpact(current,'termination'),
          paragraph('原进程会被强制结束，已发送的写入可能仍然生效。请保留草稿并核对结果。',true),
          paragraph('原进程退出后仍需单独确认停用。'),
          buttons(action('back','返回等待',()=>run(async()=>{
            await current.cancel()
            reservation=null
            await show()
          })),action('confirm','强制结束',()=>run(async()=>{
            await current.confirm()
            reservation=null
            await show()
            message('已要求结束原进程，请核对任务结果。')
          }),true)))
        dialog.scrollTop=0
      }),
      finish:update?update.finish:()=>confirm('完成停用',[title(),paragraph('请先核对已保存的内容、任务历史和未确认的写入。')],async()=>{
        await toggle(p.name,p.stamp,false,undefined,id)
        await load()
        locate(p.name)
        message(p.name+' 已停用。')
      },p.name)
    })
    body.replaceChildren(panel)
    dialog.scrollTop=0
  }
  function recoveryButton(service){
    const plan=recoveryPlan(service)
    if(!plan)return null
    const target=service.plugin+' · '+service.name+' v'+service.version
    const button=action('recover',plan.label,()=>run(async()=>{
      async function connect(proceed){
        await proceed()
        reservation=null
        await refreshService(service.plugin)
        message('已请求重新连接。请刷新状态并核对待确认的写入。')
      }
      if(plan.retry)return connect(plan.retry)
      reservation=await plan.prepare()
      const current=reservation
      const impact=await review(service.plugin,{includeServices:false}).catch(()=>null)
      body.replaceChildren(h('strong','','恢复服务 · '+target),
        paragraph('安装修订 '+service.stamp.slice(0,12)+' · 实例 '+service.health.instance.slice(0,12)),
        ...describe(current.service),
        processImpact(current),
        paragraph(current.force?'服务持续无响应。确认后将关闭原进程组，正在执行的任务可能中断。':
          '服务已通过空闲检查，确认后会关闭原实例并重新连接。',current.force),
        paragraph('请先保留未保存的编辑。重新连接不会重发写入、运行或生成请求。'),
        impactView(impact),buttons(action('back','取消',back),
          action('confirm',current.force?'终止并恢复':'重新连接',()=>run(()=>connect(current.confirm)),true)))
      dialog.scrollTop=0
    }))
    button.ariaLabel=plan.label+' '+target
    button.dataset.service=service.name
    return button
  }
  function render(){
    cancel()
    for(const t of tabs)role('updates-'+t).ariaPressed=String(t===kind)
    file.accept=kind==='plugin'?'.zip,.rmtplugin':'.zip,.rmtplugin,.rmtui'
    const choose=action('choose',kind==='plugin'?'选择插件包':'选择界面包',()=>{
      file.value=''
      file.click()
    },true)
    const {ui,frontend,plugins}=catalog
    find('#updates-title').textContent=kind==='plugin'?'插件中心':'软件与界面更新'
    if(kind==='workbench'){
      body.replaceChildren(releaseCard(),preferences())
      return
    }
    if(kind==='frontend'){
      const next=frontend.installedVersion
      const bundled=frontend.builtinName??(frontend.builtinVersion!=='0.0.0')
      const resetTitle=bundled?'恢复默认工作台':'清除工作台安装与回退记录并进入恢复页面'
      const changed=(next||frontend.builtinVersion)!==ui.activeVersion||Boolean(next)===ui.builtin
      body.replaceChildren(releaseCard(),h('div','update-row',h('div','',
        h('bdi','',(ui.builtin?'默认工作台':'已安装工作台')+' · '+ui.activeVersion),
        h('small','',(bundled?'默认工作台 '+frontend.builtinVersion:'本发行未附带工作台')+' · '+(ui.trust?'已配置发布公钥':'未配置发布公钥'))),choose),
        paragraph('请选择签名工作台插件（.rmtplugin）'+(bundled?'或与本版匹配的默认工作台 ZIP':'')+'。安装后可立即切换或重新启动。'),
        ...(changed?[paragraph('下次启动将使用'+(next?'界面 '+next:bundled?'默认工作台':'恢复页面')+'。')]:[]),
        ...(ui.trust?[]:[paragraph('请使用预置发布公钥的工作台，或由维护者在可信程序目录配置 rmt-release.pub 后重启。',true)]),
        paragraph(frontend.stateWarning||ui.warning||'',true),
        buttons(catalog.switchable&&!window.rmtRecovery?action('switch-ui','立即切换工作台',()=>{
          const sha256=catalog.switchable
          confirm('切换工作台',[paragraph('将先保存各工作区。仍有界面任务时，请等待完成或明确停止后再切换。')],()=>pluginsRuntime.switchWorkbench(sha256))
        }):null,frontend.previousVersion?action('rollback-ui','回退到 '+frontend.previousVersion,
          ()=>confirmUI('rollbackUI','回退到界面 '+frontend.previousVersion)):null,
        (next||frontend.stateWarning||!ui.builtin)?action('reset-ui',resetTitle,
          ()=>confirmUI('resetUI',resetTitle)):null))
      choose.disabled=!ui.trust
      return
    }
    const list=h('div','update-list')
    const remote=latest()
    const updates=remote.filter(item=>available(item)&&plugins.some(p=>p.name===item.name))
    const nav=h('div','plugin-nav')
    for(const [key,label] of [['installed','已安装 · '+plugins.length],['discover','发现插件'],['available','可更新'+(feed.plugins?' · '+updates.length:'')]]){
      const tab=action(key,label,()=>run(async()=>{
        section=key
        query=''
        if(key!=='installed'&&!feed.plugins)await check()
        render()
      }))
      tab.ariaPressed=String(section===key)
      nav.append(tab)
    }
    const search=field('input','search','搜索插件')
    search.placeholder='搜索名称、标识或说明'
    search.value=query
    function filter(){
      const needle=query.trim().toLowerCase()
      for(const row of list.querySelectorAll('[data-plugin]'))row.hidden=!row.dataset.keywords.includes(needle)
      empty.hidden=!!list.querySelector('[data-plugin]:not([hidden])')
    }
    search.oninput=()=>{query=search.value;filter()}
    const empty=paragraph(section!=='installed'&&!feed.plugins?'请刷新目录，或在软件更新中检查分发源。':
      section==='available'?'没有匹配的可用更新。':'没有匹配的插件。')
    choose.textContent='从本地安装'
    if(section==='discover')for(const item of remote){
      if(plugins.some(p=>p.name===item.name))continue
      const row=h('div','update-row',h('div','',h('bdi','',item.displayName),
        h('small','',origin[item.origin]+' · '+item.name+' · '+item.version),
        h('small','',item.notes),item.problem?h('small','update-warning',item.problem):null),
        action('details','详情',()=>details(null,item)),available(item)?installButton(item,null):null)
      row.dataset.plugin=item.name
      row.dataset.keywords=row.textContent.toLowerCase()
      list.append(row)
    }
    for(const p of plugins.toSorted((a,b)=>Number(a.bundled)-Number(b.bundled))){
      const item=remote.find(i=>i.name===p.name)
      if(section==='discover'||section==='available'&&!available(item))continue
      const row=h('div','update-row',h('div','',h('bdi','',p.displayName||p.name),
        h('small','',[p.name,p.version,origin[p.origin],p.compatible===false?'不兼容':p.enabled?p.frontend?'已启用 · 界面'+state(p):'已启用':p.pendingReview?'待确认':'已停用'].filter(Boolean).join(' · ')),
        p.compatibilityError?h('small','update-warning',p.compatibilityError):null,
        ...platformLines(p),runtimeLine(p),...serviceLines(p),...dependencyLines(p),
        ...(p.warnings||[]).map(text=>h('small','update-warning',text))))
      const group=services.filter(s=>s.plugin===p.name&&s.stamp===p.stamp)
      const waiting=group.some(s=>s.drain)
      for(const service of group){
        row.firstChild.append(...describe(service))
        const recover=recoveryButton(service)
        if(recover)row.append(recover)
      }
      if(group.length){
        if(waiting)row.firstChild.append(h('small','update-warning','正在等待停用，已暂停接收新工作。'))
        const drain=drainButton(p,group)
        if(drain)row.append(drain)
        row.append(action('health','刷新状态',()=>run(()=>refreshService(p.name))))
      }
      row.dataset.plugin=p.name
      row.dataset.keywords=(row.textContent+' '+(p.description||'')).toLowerCase()
      const settings=p.enabled&&pluginsRuntime?.settingsTarget?.(p.name)
      if(settings&&settings.stamp===p.stamp)
        row.append(action('settings','设置',()=>run(()=>pluginsRuntime.invokeCommand(settings))))
      if(!p.enabled&&p.workspaceStorage&&pluginsRuntime?.retained)
        row.append(action('retained','留存资料',()=>run(()=>showRetained(p))))
      if(p.serviceRequirements?.length){
        const missing=p.serviceRequirements.filter(need=>need.required&&!need.choices.some(c=>
          c.plugin===need.selected?.plugin&&c.stamp===need.selected.stamp))
        if(missing.length)row.firstChild.append(h('small','update-warning','请核对必需的服务提供方 · '+missing.map(n=>n.service).join('、')))
        const optional=p.serviceRequirements.filter(need=>!need.required&&!need.choices.some(c=>
          c.plugin===need.selected?.plugin&&c.stamp===need.selected.stamp))
        if(optional.length)row.firstChild.append(h('small','update-warning','可选服务未绑定，请在「服务提供方」核对 '+optional.map(n=>n.service).join('、')))
        row.append(action('providers','服务提供方',()=>showProviders(p)))
      }
      row.append(action('details','详情',()=>details(p,item)))
      if(!waiting&&available(item))row.append(installButton(item,p))
      else if(item?.available&&item.problem)row.firstChild.append(h('small','update-warning',item.problem))
      if(!p.bundled&&!p.enabled)row.append(action('remove','卸载',()=>run(()=>removePlugin(p))))
      if(!waiting&&(p.platform?.missingOptional?.length||p.runtime||p.enabled&&(p.services?.length||p.warnings?.length))){
        const retry=action('recheck','重新检测',()=>run(async()=>{
          message('正在重新检测运行环境并刷新已启用的服务…')
          publishCatalog(await request('plugins.refresh'))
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
      if(p.pendingReview&&!p.enabled)row.append(action('stay-off','保持停用',()=>run(async()=>{
        publishCatalog(await request('plugins.declinePending',{name:p.name,stamp:p.stamp}))
        await load()
        locate(p.name)
        message(p.name+' 保持停用。')
      })))
      if(!waiting)row.append(toggle)
      list.append(row)
    }
    list.append(empty)
    const all=section==='available'&&updates.length?action('all','全部更新',()=>run(()=>reviewOnline(updates)),true):null
    const choices=section==='installed'?executionChoices(catalog):[]
    const pending=choices.length?action('review-pending','核对待确认项（'+choices.length+'）',()=>run(async()=>{
      try{
        await reviewPending(choices)
        await pluginsRuntime.ready()
      }finally{await load()}
      message('已核对 '+choices.length+' 个插件。请在列表中检查启用和服务状态。')
    }),true):null
    const stores=section==='installed'&&pluginsRuntime?.privateData?action('private-data','管理私有资料',()=>run(showPrivateData)):null
    body.replaceChildren(nav,h('div','plugin-toolbar',search,checkButton(),choose,all,pending,stores),
      h('small','',sourceName()+' · '+channelName()+' · 停用插件后可迁入留存资料、回退或卸载'),list)
    filter()
  }
  function back(){message('');render()}
  async function confirm(label,lines,go,plugin){
    message('')
    const impact=plugin&&await review(plugin)
    async function proceed(){
      if(plugin&&JSON.stringify(await review(plugin))!==JSON.stringify(impact)){
        confirm(label,lines,go,plugin)
        message('任务或工作区引用已变化，请核对最新影响范围后再确认。',true)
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
  async function reportPlugin(name){
    const row=locate(name)
    const result=await review(name)
    if(!result)return message('暂时无法核对工作区引用，请稍后重试。',true)
    if(!row||!result.reports.length)return
    const report=h('div','update-impact')
    report.dataset.role='updates-report'
    for(const {owner,report:content} of result.reports){
      report.append(h('strong','',content.title))
      for(const text of content.warnings??[])report.append(h('div','update-warning',text))
      for(const text of content.details??[])report.append(h('div','',text))
      if(content.note)report.append(paragraph(content.note))
      if(content.action)report.append(action('review',content.action,()=>{
        dialog.close()
        checkTools(owner,name)
      }))
    }
    row.after(report)
    report.scrollIntoView({block:'nearest'})
  }
  function confirmUI(method,title){
    confirm(title,[paragraph('下次启动将'+title+'。当前工作区和任务不会被中断。')],async()=>{
      await request('updates.'+method)
      delete feed.frontend
      await load()
      message('已保存，请完全退出后重新启动工作台。')
    })
  }
  async function toggle(name,stamp,enabled,allowServices,waitId,allowFrontend){
    publishCatalog(await changePlugin({name,stamp,enabled,allowServices,waitId,allowFrontend}))
    await pluginsRuntime.ready()
  }
  function serviceChoices(p){
    const runtime=p.runtimeService
    const fields=[]
    const view=h('section','update-impact',h('strong','','选择要启用的贡献'),
      paragraph('只启用勾选的贡献。更改选择前请先停用插件。'+
        (runtime.channels?'已选服务共享进程和内存，重启会同时中断它们。':'')))
    function choice(role,name,label){
      const box=field('input',role,name)
      box.type='checkbox'
      box.value=name
      view.append(h('label','update-trust',box,h('bdi','',label)))
      return box
    }
    const ui=p.installScope?.mixed?choice('allow-frontend',p.name,'界面 · '+p.displayName):null
    for(const [name,version] of Object.entries(runtime.provides)){
      const contract=(runtime.channels?.[name]??runtime).contract
      const label=name+' v'+version+(contract?.publisher?' · '+contract.publisher+' / '+contract.contractId:'')
      fields.push(choice('allow-service',name,label))
    }
    return {view,ui,selection:()=>fields.filter(box=>box.checked).map(box=>box.value)}
  }
  async function confirmPlugin(p,operation){
    const enable=operation==='enable',rollback=operation==='rollback'
    const choices=enable&&(p.installScope?.mixed||p.runtimeService?.channels)?serviceChoices(p):null
    const impact=await review(p.name)
    if(!rollback&&((enable&&p.bundled&&!choices)||(!enable&&unaffected(impact)))){
      return run(async()=>{
        await toggle(p.name,p.stamp,enable)
        await load()
        locate(p.name)
        message(p.name+(enable?' 已启用。':' 已停用。'))
      })
    }
    const label=rollback?'确认回退':enable?p.bundled?'启用':'信任并启用':'停用'
    confirm(label,[h('bdi','',p.name+' · '+p.version),paragraph(p.path),
      ...(enable&&p.runtime?[runtimeLine(p)]:[]),
      ...(choices?[choices.view,...dependencyLines(p)]:[]),
      paragraph(rollback?'将插件文件切换到 '+p.previousVersion+'，保留当前数据。回退后需重新启用。':
        enable?'请在宿主确认窗口核对本次安装的来源与权限。取消后保持停用。':
          '停用会中断该插件的服务。依赖它的任务和触发器可能停止，请确认相关任务已结束。',true)],async()=>{
      if(rollback)return apply('rollbackPlugin',{name:p.name,stamp:p.stamp})
      const selected=choices?.selection()
      if(choices&&!selected.length&&!choices.ui?.checked)return message('请至少选择一项贡献。',true)
      await toggle(p.name,p.stamp,enable,selected,undefined,choices?.ui?.checked)
      await load()
      message(p.name+(enable?' 已启用，服务状态见插件列表。':' 已停用。'))
      if(enable)reportPlugin(p.name)
      else locate(p.name)
    },enable?null:p.name)
  }
  async function apply(method,params,trust=false){
    const data=await request('updates.'+method,params)
    if(data.catalog)publishCatalog(data.catalog)
    if(kind==='plugin'){
      const others=(feed.plugins??[]).filter(item=>item.name!==data.result?.name)
      role('updates').classList.toggle('upgrade-dot',pendingUpdates(others).length>0)
    }
    delete feed[scope()]
    ticket=null
    let pending=false
    try{
      pending=trust&&!data.warning&&!await enableInstalled(data)
    }finally{
      await load()
    }
    if(data.warning)return message(data.warning,true)
    if(pending)return confirmPlugin(catalog.plugins.find(p=>p.name===data.result.name),'enable')
    if(kind==='plugin')locate(data.result.name)
    message(kind==='frontend'?'界面包已安装，可立即切换或重新启动。':
      data.result.name+' '+data.result.version+(trust?' 已安装并启用。':' 已就绪，尚未启用。'))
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
    if(info.kind==='frontend')kind='frontend'
    const plugin=kind==='plugin'
    if(plugin){section="installed";query=""}
    const from=plugin?info.installedVersion:catalog.frontend.installedVersion||catalog.ui.activeVersion
    const title=plugin?info.displayName+' · '+info.name:'工作台界面'
    const signed=info.pinned||info.signed
    const lines=[h('bdi','',title),paragraph((from?from+' → ':'')+info.version+' · '+info.files+' 个文件 · '+bytes(info.bytes||info.size)),
      paragraph(info.pinned?'已与本版默认工作台逐文件核对。':signed?'已通过发布签名验证。':'此插件未签名，请确认来源可信。',!signed),
      paragraph(plugin?'默认仅安装文件。'+(from?'将备份当前插件，插件目录内自行添加的文件不会合并到新版。':''):
        '适用工作台 '+info.host+'。下次启动生效，未能启动时将恢复可用界面。'),
      h('code','update-hash','SHA-256 · '+info.sha256)]
    if(plugin)lines.push(h('div','','来源 · 本地文件 ',h('bdi','',selected.name)),disclosures(info))
    lines.push(...platformLines(info))
    const runtime=runtimeLine(info)
    if(runtime)lines.push(runtime)
    if(plugin&&from){
      const p=catalog.plugins.find(p=>p.name===info.name)
      lines.push(updateDiff(info,origin[p?.origin]||'本地','本地文件 · '+selected.name))
      return reviewUpdate(p,info,lines)
    }
    const trust=plugin&&trustOption(lines)
    confirm(from?'确认更新':'确认安装',lines,()=>apply('install',{ticket},trust.checked))
  }
  openUpdates=async(name,disable=false,page="plugin")=>{
    if(dialog.open||busy)return
    find('#tool-menu:popover-open')?.hidePopover()
    kind=page
    section='installed'
    query=''
    catalog=null
    body.replaceChildren()
    dialog.showModal()
    const closed=new Promise(resolve=>dialog.addEventListener('close',resolve,{once:true}))
    await run(async()=>{
      await load()
      if(!name)return
      const entry=catalog.plugins.find(p=>p.name===name)
      if(disable&&entry?.enabled&&services.some(s=>s.plugin===name&&s.drain)){
        locate(name)
        message('已有停用等待，请查看等待状态。')
      }else if(disable&&entry?.enabled)confirmPlugin(entry,'disable')
      else if(!locate(name))message('未找到 '+name+'，请从可信来源选择对应的插件包。')
    })
    return closed
  }
  for(const t of tabs)role('updates-'+t).onclick=()=>{kind=t;run(load)}
  role('updates').onclick=role('plugin-packages').onclick=()=>openUpdates()
  role('software').onclick=()=>openUpdates(null,false,'workbench')
  async function startup(){
    config=await request('updates.settings')
    if(dialog.open||!config.settings.autoCheck||!config.trust)return
    background=true
    try{
      // Discovery includes uninstalled packages. Only notify for compatible updates
      // of existing installations. A broken plugin index must not hide host updates.
      const plugins=await request('updates.check',{scope:'plugins'}).catch(()=>null)
      if(plugins){
        feed.plugins=plugins
        const updates=pendingUpdates(plugins)
        role('updates').classList.toggle('upgrade-dot',updates.length>0)
        if(updates.length)notify(updates.length+' 个插件可更新，请到插件中心「可更新」选择安装时间。')
      }
      if(config.deferred||dialog.open)return
      const items=await request('updates.check',{scope:'workbench'})
      feed.workbench=items
      const item=items.find(available)
      if(!item)return
      role('software').classList.add('upgrade-dot')
      notify('工作台 '+item.version+' 可用，点「更新」查看详情。')
      if(config.settings.autoDownload){
        try{await downloadHost(item,true)}
        catch(e){notify('自动下载失败，可在「更新」中重试。'+(e.detail||''))}
      }
    }finally{
      background=false
      autoProgress=''
      const line=body.querySelector('.release-progress')
      if(line)line.textContent=prepared?'下载已完成，确认后重启安装。':''
    }
  }
  setTimeout(()=>startup().catch(()=>{}),1500)
  file.onchange=()=>{const selected=file.files?.[0];if(selected)run(()=>preview(selected))}
  dialog.oncancel=e=>{if(busy)e.preventDefault()}
  close.onclick=()=>dialog.close()
  dialog.onclose=cancel
}
