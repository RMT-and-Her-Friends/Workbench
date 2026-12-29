import {buildPrompt,parseDraft} from './ai-draft.js'
import {inspect,parse,size,human,pathList} from './inspect.js'
import {create} from './templates.js'

const $=id=>document.getElementById(id)
const errorText=error=>error?.detail||error?.message||String(error)
const examples={
  create:[
    ['番茄钟','做一个专注计时器，可以暂停、重置和休息。记录今天完成的专注次数。'],
    ['待办清单','做一个待办清单，可以添加、勾选、筛选和删除任务，重启后保留。'],
    ['文本工具','做一个文本去重工具，支持逐行去重、忽略大小写和显示统计。']
  ],
  edit:[
    ['增加存储','在本机保存当前状态，下次打开插件时恢复。'],
    ['改进布局','改善窄窗口下的布局，保留已有功能。'],
    ['键盘操作','为主要操作加入键盘支持，并在界面上标出快捷键。']
  ],
  repair:[
    ['修复报错','根据检查结果和预览报错修复问题，尽量少改动文件。'],
    ['检查交互','检查事件绑定和界面状态，修复没有响应的按钮。']
  ]
}

function node(tag,text){
  const el=document.createElement(tag)
  el.textContent=text
  return el
}
function grants(files){
  const {front}=parse(files)
  const result=new Set()
  if(Array.isArray(front?.permissions))for(const p of front.permissions)result.add(String(p))
  for(const [service,list] of Object.entries(front?.servicePermissions??{})){
    if(Array.isArray(list))for(const p of list)result.add(service+' / '+p)
  }
  return result
}

// Never render model output as markup or import proposed modules while reviewing.
function compare(change){
  const box=$('aiCompare')
  box.replaceChildren()
  const {before,after}=change
  const left=before?.split('\n')??[],right=after.split('\n')
  let first=0,last=0
  while(first<left.length&&left[first]===right[first])first++
  while(last<Math.min(left.length,right.length)-first&&left[left.length-1-last]===right[right.length-1-last])last++
  function pane(label,lines){
    const wrap=node('div',''),pre=node('pre','')
    if(first)pre.append(lines.slice(0,first).join('\n')+'\n')
    pre.append(node('mark',lines.slice(first,lines.length-last).join('\n')))
    if(last)pre.append('\n'+lines.slice(-last).join('\n'))
    wrap.append(node('b',label),pre);box.append(wrap)
    if(first>2)pre.scrollTop=(first-2)*parseFloat(getComputedStyle(pre).lineHeight)
  }
  if(before!==undefined)pane('修改前',left)
  pane(before===undefined?'新增文件':'修改后',right)
}

export function setupAI(ctx,{manager,snapshot,apply,run}){
  const panel=$('aiPanel'),input=$('aiRequest'),generate=$('aiGenerate')
  const modes=Array.from($('aiModes').children)
  let mode,base,template,provider,draft,job,loading=0,saving=false
  const requests=new Map()
  function status(text='',kind=''){
    $('aiStatus').textContent=text
    $('aiStatus').className=kind
  }
  function update(){
    const working=!!job||saving,review=!!draft
    panel.classList.toggle('reviewing',review)
    $('aiCompose').hidden=review;$('aiReview').hidden=!review
    for(const id of ['aiApply','aiPreview','aiBack']){
      $(id).hidden=!review
      $(id).disabled=working
    }
    $('aiManager').hidden=!!provider||working||review
    $('aiClose').disabled=saving
    $('aiStop').hidden=!job
    $('aiStop').disabled=!!job?.stopping
    $('aiRefresh').disabled=working
    input.readOnly=working
    for(const btn of [...modes,...$('aiExamples').children])btn.disabled=working
    generate.hidden=working||review
    generate.disabled=!provider||!input.value.trim()
    if($('aiContext').open&&!review)showContext()
  }
  async function connect(){
    const serial=++loading
    provider=null;status();update()
    $('aiModel').textContent='正在读取工作台的模型设置…'
    $('aiBase').textContent=''
    $('aiRefresh').disabled=true
    try{
      const api=await ctx.services.discover('ai',1)
      if(!api)throw Error('请在插件中心安装并启用支持单次生成的 AI 服务。')
      if(!['assistance','complete','cancelComplete'].every(op=>api.supports(op)))
        throw Error('当前服务缺少单次生成或取消能力，请更换服务或检查模型调用权限。')
      const target=await api.call('assistance',{})
      if(serial!==loading)return
      if(!target?.model)throw Error('请先在 AI 对话中配置模型，然后点击刷新。')
      if(typeof target.base!=='string')throw Error('AI 服务未返回模型地址。')
      provider={api,base:target.base,model:target.model}
      $('aiModel').textContent=target.model
      $('aiBase').textContent=target.base
    }catch(error){
      if(serial!==loading)return
      $('aiModel').textContent='模型暂不可用'
      status(errorText(error),'warn')
    }finally{if(serial===loading)update()}
  }
  function prompt(){
    const fresh=mode==='create'
    const selection=base.selection
    const at=fresh?'':'当前文件 '+base.file+'，选区字符位置 '+selection.join(' ~ ')+'。'
    const diagnostic=mode==='repair'?base.diagnostics:''
    const text=buildPrompt({request:input.value,files:fresh?template:base.files,
      fresh,diagnostics:at+diagnostic,repairId:mode==='repair'?base.name:undefined})
    if(size(text)>400*1024)throw Error('上下文超过 400 KiB，请缩小项目。')
    return text
  }
  function showContext(){
    const preview=$('aiContext').querySelector('pre')
    try{preview.textContent=prompt()}catch(error){preview.textContent=errorText(error)}
  }
  function choose(next){
    mode=next
    for(const b of modes)b.setAttribute('aria-pressed',String(b.dataset.mode===mode))
    const fresh=mode==='create',repair=mode==='repair'
    $('aiLabel').textContent=fresh?'描述你想做的插件':(repair?'问题描述':'希望怎样修改')+' · '+base.title
    input.placeholder=examples[mode][0][1]
    input.value=requests.get(mode)??(repair&&base.diagnostics?examples.repair[0][1]:'')
    $('aiExamples').replaceChildren(...examples[mode].map(([title,sample])=>{
      const b=node('button',title)
      b.onclick=()=>{input.value=sample;input.oninput();input.focus()}
      return b
    }))
    const count=Object.keys(base.files).length
    const bytes=Object.values(base.files).reduce((n,f)=>n+size(f),0)
    $('aiScope').textContent=fresh?'将发送需求、开发规则和空白模板。不会发送当前项目。':
      '将发送需求、开发规则、当前文件和选区位置、项目全部 '+count+' 个文件（'+human(bytes)+'）'+
      (repair&&base.diagnostics?'以及检查结果和最近一次预览错误':'')+'。请先移除敏感信息。'
    if(provider)status()
    update()
  }
  function review(result,fresh){
    const check=inspect(result.files)
    if(check.errors.length)throw Error('方案未通过检查，草稿未修改。\n'+check.errors.slice(0,4).map(i=>i.file+' · '+i.message).join('\n'))
    const changes=fresh?pathList(result.files).map(name=>({name,after:result.files[name]})):result.changes
    const previous=fresh?new Set():grants(base.files)
    const added=[...grants(result.files)].filter(p=>!previous.has(p))
    $('aiPermissions').textContent=added.length?(fresh?'申请权限  ':'新增权限  ')+added.join('、'):'没有新增权限'
    $('aiPermissions').classList.toggle('warn',added.length>0)
    $('aiName').textContent=(check.doc.displayName||check.doc.name)+' · '+check.doc.name+' · '+changes.length+' 个文件'
    $('aiSummary').textContent=result.summary
    $('aiCheck').textContent=(check.warnings.map(i=>i.message).join(' ')||'结构检查通过。')+' 请先核对代码。选择预览会在模拟环境中执行这些文件。'
    $('aiApply').textContent=fresh?'仅创建':'仅应用'
    $('aiPreview').textContent=fresh?'创建并预览':'应用并预览'
    $('aiFiles').replaceChildren(...changes.map(change=>{
      const b=node('button',change.name)
      b.onclick=()=>{
        for(const f of $('aiFiles').children)f.classList.toggle('selected',f===b)
        compare(change)
      }
      return b
    }))
    draft=result;status();update()
    $('aiFiles').children[0].click();panel.scrollTop=0
  }
  async function stop(){
    const pending=job
    if(!pending||pending.stopping)return
    pending.stopping=true;update();status('正在停止…','working')
    try{await pending.api.call('cancelComplete',{id:pending.id})}
    catch(error){
      if(job!==pending)return
      status('未确认停止，迟到的结果会被丢弃。'+errorText(error),'warn')
      job=null;update()
    }
  }
  async function submit(){
    if(!provider||job||draft||saving)return
    const {api,model,base:address}=provider
    const fresh=mode==='create'
    let content
    try{content=prompt()}catch(error){status(errorText(error),'error');return}
    const task={api,id:crypto.randomUUID(),stopping:false}
    job=task
    status('正在生成代码，原项目保持不变…','working')
    update()
    try{
      const response=await api.call('complete',{id:task.id,model,base:address,prompt:content},{timeout:615000})
      if(job!==task||task.stopping)return
      const result=parseDraft(response?.text,fresh?template:base.files,{fresh,repairId:mode==='repair'?base.name:undefined})
      review(result,fresh)
    }catch(error){
      if(job===task&&!task.stopping)status(errorText(error),'error')
    }finally{
      if(job===task){
        if(task.stopping)status('已停止，项目未修改。')
        job=null;update()
      }
    }
  }
  async function accept(preview){
    if(!draft||job||saving)return
    saving=true;update()
    try{
      await apply(base,draft,mode==='create')
      requests.clear();panel.close()
      if(preview)run()
    }catch(error){status(errorText(error),'error')}
    finally{saving=false;update()}
  }
  function close(){
    if(saving)return
    if(job){stop();job=null}
    loading++;provider=null;draft=null
    panel.close()
  }
  for(const b of modes)b.onclick=()=>choose(b.dataset.mode)
  input.oninput=()=>{requests.set(mode,input.value);if(provider&&!job)status();update()}
  input.onkeydown=e=>{
    if(!e.isComposing&&(e.ctrlKey||e.metaKey)&&e.key==='Enter'){e.preventDefault();generate.click()}
  }
  $('aiContext').ontoggle=()=>{if($('aiContext').open)showContext()}
  $('aiClose').onclick=close
  panel.oncancel=e=>{e.preventDefault();close()}
  $('aiManager').onclick=async()=>{try{await manager();close()}catch(error){status(errorText(error),'error')}}
  $('aiBack').onclick=()=>{draft=null;status();update();input.focus()}
  $('aiApply').onclick=()=>accept(false)
  $('aiPreview').onclick=()=>accept(true)
  $('aiRefresh').onclick=connect
  $('aiStop').onclick=stop
  generate.onclick=submit
  ctx.onDispose(close)
  return {
    busy:()=>!!job||saving,
    open(initial){
      const current=snapshot()
      if(current.id!==base?.id||current.revision!==base?.revision)requests.clear()
      base=current;draft=null
      template=create('blank','new-plugin','新插件')
      $('aiContext').open=false
      choose(initial);panel.showModal();input.focus()
      connect()
    }
  }
}
