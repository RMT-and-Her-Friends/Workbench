import {h,icon} from '../../sdk/platform/dom.js'
import {request} from '../../sdk/platform/protocol.js'
import {role,tool,notify,confirmAction,detail} from './ui-controls.js'

const sources={app:'工作台',plugin:'插件',mcp:'MCP'}
const levels={error:'错误',warn:'警告',info:'信息',debug:'调试'}
const thresholds={off:'关闭',error:'仅错误',warn:'警告及以上',info:'普通',debug:'调试'}
const fields={itemId:'项目编号',nodeId:'节点编号',runId:'运行编号',parentId:'父任务',mode:'运行方式',name:'名称',
  value:'值',reason:'原因',state:'状态',status:'状态',server:'服务',plugin:'插件',origin:'调用方',fields:'参数名',
  operation:'操作',provider:'提供方',elapsedMs:'耗时 (ms)',platform:'系统',version:'版本',logger:'记录器'}
const tags={manual:'手动',debug:'调试',task:'异步任务',started:'开始',success:'成功',completed:'完成',
  error:'错误',failed:'失败',cancelled:'已取消',denied:'已拒绝',approval:'等待授权',plugin:'插件',local:'本机'}
const mark=(el,key)=>{el.dataset.role='journal-'+key;return el}
function button(key,label,action,glyph,compact=false){
  const b=mark(glyph?tool(glyph,label,action):h('button','',label),key)
  b.type='button'
  b.onclick=action
  if(glyph&&!compact)b.append(h('span','',label))
  return b
}
function select(key,label,options,value=''){
  const el=mark(h('select'),key)
  el.ariaLabel=label
  for(const [id,name] of Object.entries(options))el.add(new Option(name,id))
  el.value=value
  return el
}
function input(key,type,value){
  const el=mark(h('input'),key)
  el.type=type
  el.value=value??''
  return el
}
function dialog(title,ok,submit){
  const d=h('dialog','j-dialog'),form=h('form'),warning=h('p','j-warning')
  const save=button('confirm',ok)
  save.type='submit'
  save.className='primary'
  const body=h('div')
  const cancel=()=>d.close()
  form.append(h('div','dialog-title',h('h2','',title),tool('close','关闭',cancel)),body,warning,
    h('div','j-between',button('cancel','取消',cancel),save))
  d.append(form)
  d.onclose=()=>d.remove()
  form.onsubmit=async e=>{
    e.preventDefault()
    if(save.disabled)return
    save.disabled=true
    try{await submit();d.close()}catch(e){warning.textContent=e.detail||e.message}
    finally{save.disabled=false}
  }
  document.body.append(d)
  d.showModal()
  return body
}
async function settings(refresh,sourceOptions){
  const config=await request('journal.settings')
  const level=select('default','默认级别',thresholds,config.level)
  const days=input('days','number',config.days),size=input('capacity','number',config.maxMB)
  for(const [el,max] of [[days,365],[size,512]]){
    el.required=true
    el.min=1
    el.max=max
  }
  const options=h('details','',h('summary','','按来源设置'))
  const overrides={}
  for(const [key,name] of sourceOptions(config)){
    const el=select('level-'+key,name,{'':'跟随默认',...thresholds},config.sources[key])
    overrides[key]=el
    options.append(h('label','',name,el))
    if(el.value)options.open=true
  }
  const body=dialog('日志设置','保存',async()=>{
    const sources={}
    for(const [key,el] of Object.entries(overrides))if(el.value)sources[key]=el.value
    await request('journal.configure',{level:level.value,sources,days:days.valueAsNumber,maxMB:size.valueAsNumber})
    refresh()
  })
  body.append(h('p','','普通级别保留运行摘要。调试级别还会记录步骤、参数名等细节。'),
    h('label','','默认级别',level),options,h('label','','保留天数',days),h('label','','最大容量 (MB)',size),
    h('small','','超过任一限制时先清理较早的日志。已导出的文件单独保留。'))
}

const pad=value=>String(value).padStart(2,'0')
function display(key,value,labels){
  if(typeof value==='object')return JSON.stringify(value)
  if(['mode','state','status','operation','provider','origin'].includes(key)){
    if(Object.hasOwn(tags,value))return tags[value]
    if(Object.hasOwn(labels.tags??{},value))return labels.tags[value]
  }
  return String(value)
}

export function initJournal({workspaces,commands}){
  function labelsFor(source){
    if(Object.hasOwn(sources,source))return {name:sources[source]}
    for(const provider of workspaces.values()){
      if(provider.journalLabels?.source===source)return provider.journalLabels
    }
    return {name:source}
  }
  function sourceOptions(config){
    const keys=config.availableSources??Object.keys(sources)
    return keys.map(id=>[id,labelsFor(id).name||id])
  }
  // Always bind indexes to the registering workspace. An item ID alone is
  // not a route when more than one workspace has reported it.
  function index(){
    const entries=[]
    for(const [owner,workspace] of workspaces){
      const items=workspace.journalItems?.()
      if(!Array.isArray(items))continue
      for(const item of items){
        if(item?.id&&item.name)entries.push({id:item.id,name:item.name,owner,labels:workspace.journalLabels??{}})
      }
    }
    return entries
  }
  function target(id,source){
    const matches=index().filter(row=>row.id===id)
    if(matches.length===1)return matches[0]
    const bySource=matches.filter(row=>row.labels.source===source)
    return bySource.length===1?bySource[0]:null
  }
  const toggle=role('journal-toggle')
  const compact=button('compact','工作台日志 (Ctrl+J)',()=>toggle.click(),'journal',true)
  document.querySelector('.top .drag').after(compact)
  const panel=h('section'),rows=mark(h('div','j-rows'),'rows'),extra=h('div','j-extras')
  panel.id='journal'
  panel.ariaLabel='工作台日志'
  panel.hidden=true
  let filters={},trace='',paused=false,revision=-1,seen=0,stamp=0,loading=false,unread=false
  let entries=[],more=false,warning='',file='',debounce,poll
  const source=select('source','来源',{'':'全部来源',...sources})
  const level=select('level','级别',{'':'全部级别',...levels})
  const search=input('search','search')
  search.ariaLabel=search.placeholder='搜索日志'
  const filter=button('filters','按项目和时间筛选',filterDialog,'filter',true)
  const pause=button('pause','暂停',()=>{setPause(!paused);if(!paused)reload()},'pause')
  const save=button('export','导出',exportLog,'download')
  const clear=button('clear','清空全部日志',()=>confirmAction({title:'清空所有日志？',
    description:'会清空所有来源和时间的日志，包括当前筛选范围之外的记录。已经导出的文件会保留。',
    label:'清空',action:'journal-clear-ok',accept:async()=>{
      try{await request('journal.clear');seen=0;file='';reload()}catch(e){notify(detail(e))}
    }}),'trash',true)
  const configure=button('settings','日志设置',()=>settings(reload,sourceOptions).catch(e=>notify(detail(e))),'settings',true)
  const close=button('close','收起日志',()=>show(false),'close',true)
  panel.append(h('div','j-toolbar',h('strong','','日志'),source,level,h('label','j-search',icon('search'),search),filter,
    h('div','j-group',pause,save,clear,configure,close)),extra,rows)
  document.body.append(panel)
  function setPause(value){
    paused=value
    pause.ariaPressed=String(paused)
    pause.replaceChildren(icon(paused?'play':'pause'),h('span','',paused?'继续':'暂停'))
    pause.title=pause.ariaLabel=paused?'继续实时刷新':'暂停刷新，仍会记录日志'
    banner()
  }
  function query(){
    return {source:source.value,level:level.value,q:search.value.trim(),trace,
      itemId:filters.itemId||'',from:filters.from?new Date(filters.from).getTime():undefined,
      to:filters.to?new Date(filters.to).getTime()+59999:undefined}
  }
  function filterDialog(){
    const entries=index()
    const grouped=new Set(entries.map(row=>row.owner)).size>1
    const labels=grouped?{}:entries[0]?.labels??{}
    const name=labels.name||'项目'
    const key=row=>grouped?JSON.stringify([row.owner,row.id]):row.id
    const current=entries.find(row=>row.id===filters.itemId&&row.owner===filters.owner)
    const id=select(labels.source||'item',name,{'':'全部'+name})
    for(const row of entries)id.add(new Option(grouped?row.owner+' · '+row.name:row.name,key(row)))
    if(current)id.value=key(current)
    const from=input('from','datetime-local',filters.from),to=input('to','datetime-local',filters.to)
    const body=dialog('筛选日志','应用',()=>{
      if(from.value&&to.value&&from.value>to.value)throw new Error('开始时间应早于结束时间。')
      const item=entries.find(row=>key(row)===id.value)
      filters={itemId:item?.id,owner:item?.owner,from:from.value,to:to.value}
      reload()
    })
    body.append(h('p','','按本地时间筛选，留空可查看全部记录。'),
      h('label','',name,id),h('label','','开始时间',from),h('label','','结束时间',to))
  }
  function banner(){
    extra.replaceChildren()
    const active=Object.values(filters).some(Boolean)
    filter.ariaPressed=String(active)
    if(paused)extra.append(h('span','','已暂停刷新'))
    else if(unread)extra.append(button('latest','有新日志，查看最新',reload,'reload'))
    if(active||trace){
      const label=[trace&&'关联任务 '+trace.slice(0,8),index().find(row=>row.id===filters.itemId&&row.owner===filters.owner)?.name,
        filters.from&&'从 '+filters.from.replace('T',' '),filters.to&&'到 '+filters.to.replace('T',' ')].filter(Boolean).join(' · ')
      extra.append(button('reset',label||'清除筛选',()=>{trace='';filters={};reload()},'close'))
    }
    if(warning)extra.append(h('span','',warning))
    if(file)extra.append(h('span','',file),button('dismiss','关闭',()=>{file='';banner()},'close',true))
  }
  async function exportLog(){
    save.disabled=true
    try{
      const {path,count}=await request('journal.export',query())
      file='已导出 '+count+' 条 · '+path
      banner()
    }catch(e){notify(detail(e))}
    finally{save.disabled=false}
  }
  function related(id){
    trace=id
    source.value=level.value=search.value=''
    filters={}
    show(true)
  }
  function row(item){
    const d=new Date(item.time),data=item.detail||{},labels=labelsFor(item.source)
    const when=h('span','j-time',h('span','j-date',pad(d.getMonth()+1)+'-'+pad(d.getDate())+'  '),
      [d.getHours(),d.getMinutes(),d.getSeconds()].map(pad).join(':'))
    when.title=d.toLocaleString('zh-CN')+'.'+String(d.getMilliseconds()).padStart(3,'0')
    const summary=h('summary','',when,h('span','j-level',levels[item.level]),h('span','j-source',labels.name||item.source),
      h('span','j-text',item.message),h('small','',data.elapsedMs!=null?data.elapsedMs+' ms':''),icon('down'))
    const el=h('details','j-row',summary)
    el.dataset.level=item.level
    el.dataset.source=item.source
    el.dataset.id=item.id
    el.ontoggle=()=>{
      if(!el.open||el.childElementCount>1)return
      const dl=h('dl'),info=h('div','j-info',h('p','',item.message),dl)
      dl.append(h('dt','','时间'),h('dd','',when.title))
      if(item.trace)dl.append(h('dt','','关联编号'),h('dd','',item.trace))
      for(const [k,v] of Object.entries(typeof data==='string'?{value:data}:data)){
        const label=Object.hasOwn(labels.fields??{},k)?labels.fields[k]:Object.hasOwn(fields,k)?fields[k]:k
        if(v!=null&&v!=='')dl.append(h('dt','',label),h('dd','',display(k,v,labels)))
      }
      if(item.trace&&trace!==item.trace)info.append(button('related','查看关联日志',()=>related(item.trace)))
      const link=data.itemId&&target(data.itemId,item.source)
      if(link&&workspaces.get(link.owner)?.reveal){
        const label=data.nodeId?(link.labels.reveal||'定位节点'):(link.labels.open||'打开项目')
        info.append(button('reveal',label,async()=>{
          try{
            if(await workspaces.get(link.owner)?.reveal?.(data.itemId,data.nodeId))show(false)
          }catch(error){notify(detail(error))}
        }))
      }
      el.append(info)
      el.scrollIntoView({block:'nearest'})
    }
    return el
  }
  async function load(append=false){
    const ticket=++stamp
    loading=true
    try{
      const result=await request('journal.list',{...query(),limit:100,before:append?entries.at(-1)?.id:undefined})
      if(ticket!==stamp||panel.hidden)return
      warning=[result.warning,result.dropped&&'繁忙时有 '+result.dropped+' 条日志未写入'].filter(Boolean).join(' · ')
      if(!append){rows.replaceChildren();entries=[];rows.scrollTop=0;unread=false}
      rows.querySelector('.j-more')?.remove()
      entries.push(...result.items)
      more=result.more
      rows.append(...result.items.map(row))
      if(more){
        const older=button('older','加载更早的日志',()=>load(true))
        older.className='j-more'
        rows.append(older)
      }
      if(!entries.length)rows.append(h('div','j-empty','没有符合条件的日志'))
      banner()
    }catch(e){
      if(ticket===stamp){warning=detail(e);banner()}
    }finally{if(ticket===stamp)loading=false}
  }
  function reload(){clearTimeout(debounce);load()}
  let previous
  function show(open){
    if(open&&panel.hidden)previous=document.activeElement
    const restore=!open&&panel.contains(document.activeElement)
    panel.hidden=!open
    for(const b of [toggle,compact])b.ariaExpanded=String(open)
    if(open){
      request('journal.settings').then(config=>{
        const before=source.value
        source.replaceChildren(new Option('全部来源',''))
        for(const [id,name] of sourceOptions(config))source.add(new Option(name,id))
        if(before)source.value=before
      }).catch(e=>notify(detail(e)))
      setPause(false)
      search.focus({preventScroll:true})
      reload()
    }else{
      clearTimeout(debounce)
      stamp++
      loading=false
      rows.replaceChildren()
      entries=[]
      file=''
      extra.replaceChildren()
      if(restore){
        if(previous?.isConnected)previous.focus({preventScroll:true})
        if(document.activeElement===document.body||panel.contains(document.activeElement))
          (toggle.getClientRects().length?toggle:compact).focus({preventScroll:true})
      }
      previous=null
    }
    window.dispatchEvent(new Event('resize'))
    schedule(200)
  }
  // Check a cheap counter only. Avoid replacing expanded rows, text selections
  // or a page of older results while the user is reading.
  async function status(){
    try{
      if(document.hidden)return
      const state=await request('journal.status')
      if(!panel.hidden)seen=state.errors
      for(const b of [toggle,compact])b.toggleAttribute('data-unread',state.errors>seen)
      if(!panel.hidden&&!paused&&!loading&&state.revision!==revision){
        revision=state.revision
        if(rows.scrollTop>0||rows.querySelector('details[open]')||entries.length>100||rows.contains(document.activeElement)){
          unread=true
          banner()
        }else reload()
      }
    }catch{}finally{schedule(panel.hidden?4000:1200)}
  }
  function schedule(ms){clearTimeout(poll);poll=setTimeout(status,ms)}
  source.onchange=level.onchange=reload
  search.oninput=()=>{clearTimeout(debounce);debounce=setTimeout(reload,220)}
  commands.bind('journal.toggle',toggle,()=>show(panel.hidden))
  commands.bind('journal.close',close,()=>show(false))
  document.addEventListener('visibilitychange',()=>schedule(300))
  schedule(1500)
  return {related,forItem(id,owner){
    trace=''
    source.value=level.value=search.value=''
    filters={itemId:id,owner}
    show(true)
  }}
}
