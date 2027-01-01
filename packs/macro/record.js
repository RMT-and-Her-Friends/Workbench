import {listen} from './bridge.js'
import {h,icon} from '../../sdk/core.js'
import {windowFields,windowIssue,windowLabel,windowChoices} from './window.js'
import {features,request} from './bridge.js'
import {detail,notify,tool} from '../../sdk/workspace.js'
import {actionSummary,button,recordingTools,recordingNames,branches,stepTitle} from './steps.js'
import {organizer} from './organize.js'
import {openTimeline} from './timeline.js'
import {backgroundVariant} from './playback.js'

const record=(op,params)=>request('macro.record',{op,...params})
let closeSession,guardExit
export const recordingActive=()=>Boolean(closeSession||guardExit)
export const discardRecording=()=>closeSession?.()
export const guardRecordingExit=resume=>guardExit?.(resume)
listen(window,'pagehide',discardRecording)

function field(name,label,type){
  const el=h(type?'input':'select')
  if(type)el.type=type
  el.dataset.role='record-'+name
  el.ariaLabel=label
  return el
}
function duration(ms){
  const secs=Math.floor(ms/1000)
  return [Math.floor(secs/60),secs%60].map(n=>String(n).padStart(2,'0')).join(':')
}

export function recordMacro({name,steps,uuid,windows,stopPicker,insert,reviewTarget}){
  const dialog=h('dialog'),heading=h('h2','','录制宏')
  dialog.id='macro-record'
  heading.id='mr-heading'
  dialog.setAttribute('aria-labelledby',heading.id)
  const title=h('span','',name)
  title.title=name
  const body=h('div','mr-body'),footer=h('footer'),warning=h('p','mt-error')
  warning.role='alert'
  const discard=button('record-discard','取消',()=>hasDraft?confirmDiscard():close())
  const dismiss=tool('close','关闭',requestClose)
  dialog.append(h('div','dialog-title',heading,title,dismiss),
    body,h('div','mt-approval'),warning,footer)
  document.body.append(dialog)
  dialog.showModal()
  let id,receipt,timer,disposeReview,confirmation,stopCapture,hasDraft=false,stored=false,revision=0
  function confirmDiscard(resume){
    if(confirmation?.open)return
    const prompt=confirmation=h('dialog')
    const question=resume?'丢弃录制并退出工作台？':'丢弃这次录制？'
    prompt.setAttribute('aria-label',question)
    const keep=button('record-keep','继续编辑',()=>prompt.close())
    const drop=button('record-confirm-discard',resume?'丢弃并退出':'确认丢弃',()=>{
      close()
      resume?.()
    })
    keep.className='primary'
    drop.className='danger'
    prompt.append(h('h2','',question),h('p','',stored?'关闭会丢失本次整理结果，已保存的原始草稿不受影响。':'录制的操作和整理结果尚未插入宏，丢弃后无法恢复。'),h('footer','',keep,drop))
    prompt.onclose=()=>prompt.remove()
    document.body.append(prompt)
    prompt.showModal()
    keep.focus()
  }
  function guard(resume){
    if(stopCapture)stopCapture()
    else if(hasDraft)confirmDiscard(resume)
    else return false
    return true
  }
  function requestClose(){
    if(!guard())close()
  }
  function close(){
    if(closeSession!==close)return
    document.removeEventListener('keydown',escape)
    closeSession=null
    guardExit=null
    confirmation?.close()
    clearTimeout(timer)
    disposeReview?.()
    stopPicker()
    dialog.close()
    for(const image of body.querySelectorAll('img'))image.removeAttribute('src')
    body.replaceChildren()
    footer.replaceChildren()
    dialog.remove()
    if(hasDraft&&disposeReview)return release()
    if(id)return record('discard',{id,receipt}).catch(error=>notify('未确认录制已停止。'+detail(error)))
  }
  closeSession=close
  guardExit=guard
  dialog.onclose=close
  // An embedded page can receive a non-cancelable native close on Escape.
  // Stop capture or ask about the draft before the dialog loses its state.
  function escape(event){
    if(event.key!=='Escape'||event.isComposing||event.defaultPrevented||!dialog.open||confirmation?.open)return
    // Replacing capture controls with the preview can leave focus on body.
    if(!dialog.contains(event.target)&&event.target!==document.body)return
    event.preventDefault()
    if(!event.repeat)requestClose()
  }
  document.addEventListener('keydown',escape)
  dialog.oncancel=event=>{event.preventDefault();requestClose()}

  const target=field('window','录制范围')
  const fidelity=field('precision','录制精度')
  for(const [value,label] of [['smart','智能简化'],['fine','精细录制'],['raw','原始轨迹']])
    fidelity.add(new Option(label,value))
  const guidance=h('p','mr-consent')
  const precise=field('precise','同时记录进程名和窗口类','checkbox')
  const precision=h('label','',precise,'同时记录进程名和窗口类',h('small','','用于区分同名窗口'))
  const conditions=h('div','')
  const targets=new Map()
  let selector
  function chooseTarget(){
    const item=targets.get(target.value)
    conditions.replaceChildren()
    selector=precise.checked?item?.binding:item?.selector
    if(item){
      conditions.append(windowFields(selector,value=>{selector=value;update()},{role:'record-binding',pick:async()=>item.binding,pickLabel:'填入全部'}),
        h('p','mr-consent','回放时按以上条件定位。录制开始前须唯一匹配所选窗口。'))
    }
    switches.checked=target.value==='foreground'&&canSwitch
    update()
  }
  const scope=h('p','')
  const switches=field('switch','窗口切换','checkbox')
  const switchLabel=h('label','',switches,'窗口切换',h('small','','回放时激活对应窗口'))
  const contents=h('div','mr-contents')
  const choices={}
  for(const [key,label,on] of [
    ['click','鼠标点击',true],['drag','拖动',true],['wheel','滚轮',true],
    ['movement','鼠标移动',false],['navigation','导航和编辑键',true],
    ['function','功能键',true],['shortcut','组合快捷键',true],
    ['ordinary','普通按键',false],['text','输入框文字',false]
  ]){
    const input=field(key,label,'checkbox')
    input.checked=on
    choices[key]=input
    contents.append(h('label','',input,label))
  }
  const selection=h('div','mr-line',h('strong','','录制内容'))
  function selectAll(value){
    for(const option of [...Object.values(choices),switches,frames,...sources.querySelectorAll('input')]){
      if(!value||!option.disabled)option.checked=value
    }
    controls.checked=canControl&&value
    update()
  }
  selection.append(button('record-all','全部录制',()=>selectAll(true)),button('record-none','清空',()=>selectAll(false)))
  const note=h('p','mr-consent')
  const controls=field('controls','优先识别控件','checkbox')
  const frames=field('frames','关键帧缩略图','checkbox')
  const sources=h('div','mr-sources')
  const refresh=button('record-refresh','列出窗口',list,'refresh')
  const start=button('record-start','开始录制',begin)
  start.className='primary'
  start.disabled=true
  let canControl=false,canSwitch=false
  function update(){
    const screen=target.value==='desktop',follow=screen||target.value==='foreground'
    scope.textContent=screen?'鼠标使用屏幕坐标，可操作桌面和任务栏，支持跨窗口拖动。按键跟随前台。':follow?'跟随前台窗口，切换应用后继续录制。工作台自身不参与录制。':'只录制所选窗口位于前台时的操作。'
    switchLabel.hidden=!follow
    precision.hidden=!follow
    switches.disabled=!follow||!canSwitch
    controls.disabled=!choices.click.checked||!canControl
    controls.parentElement.hidden=!choices.click.checked
    start.disabled=!target.value||!follow&&!!windowIssue(selector)||!(contents.querySelector(':checked')||sources.querySelector(':checked')||!switches.disabled&&switches.checked)
    const plain=choices.ordinary.checked,text=choices.text.checked
    note.textContent=[
      plain&&!text?'普通按键包含字母、数字、空格和标点。':'',
      text?'可定位的输入框会记录修改后的完整内容。':'',
      plain&&text?'这时不重复记录普通按键。':'',
      plain||text?'插入后会保存到宏库，请勿输入敏感信息。':''
    ].join('')
    note.hidden=!note.textContent
  }
  target.oninput=target.onchange=chooseTarget
  contents.onchange=sources.onchange=switches.onchange=update
  fidelity.oninput=()=>{
    guidance.textContent=fidelity.value==='smart'?'将按键和鼠标操作整理为单步动作。':
      (fidelity.value==='raw'?'保留逐次采样的鼠标路径。':'每约 16 毫秒记录一个移动点。')+
      '保留按下、松开和重叠操作。单段最多 10 秒、512 个事件，同时最多按住 4 个键。轨迹在前台使用系统输入。'
  }
  fidelity.oninput()
  function scopes(){
    target.replaceChildren(new Option('跟随前台窗口（跨应用）','foreground'),new Option('整个桌面（屏幕坐标）','desktop'))
    target.disabled=false
    update()
  }
  async function list(){
    const previous=target.value
    start.disabled=refresh.disabled=target.disabled=true
    target.replaceChildren(new Option('正在获取窗口列表…',''))
    const rows=await windows()
    if(!dialog.open)return
    targets.clear()
    selector=undefined
    conditions.replaceChildren()
    scopes()
    for(const {row:w,selector,binding,ambiguous} of windowChoices(rows||[])){
      if(!w.window_id)continue
      const why=ambiguous?'条件重复':w.minimized?'已最小化':''
      const option=new Option(windowLabel(selector)+(why?'（'+why+'）':''),w.window_id)
      targets.set(w.window_id,{title:w.title,selector,binding})
      option.disabled=!!why
      target.add(option)
    }
    refresh.disabled=false
    refresh.textContent='刷新窗口'
    if(previous==='desktop')target.value=previous
    else if(previous&&previous!=='foreground'){
      target.add(new Option('请重新选择录制范围',''),0)
      target.selectedIndex=0
    }
    update()
    if(!target.disabled)target.focus()
  }
  async function archive(action,key){
    const {review}=await request('macro.prepareRecordingDraft',{action,...key})
    if(!dialog.open)return
    const result=await request('macro.commitRecordingDraft',{ticket:review.ticket})
    if(result.action!==action||action!=='save'&&result.id!==key.id)throw Error('草稿回执不匹配。')
    return result
  }
  function reviewDraft(draft){
    hasDraft=draft.events.length>0
    const target=reviewTarget?.()
    function current(){
      if(!target||target.current())return true
      const message=h('span','','目标宏或工具目录已变化，请重新核对。')
      const recheck=button('record-recheck','重新核对',async()=>{
        recheck.disabled=true
        message.textContent='正在核对目标宏和工具目录…'
        try{
          await target.refresh()
          if(!reviewTarget().current())throw Error('请先停止运行并返回原宏，再重新核对。')
        }catch(error){
          message.textContent=error.detail||error.message
          recheck.disabled=false
          return
        }
        if(!dialog.open||!recheck.isConnected)return
        const info=body.querySelector('.mr-draft-info')
        disposeReview()
        warning.textContent=''
        reviewDraft(draft)
        if(info)body.prepend(info)
      })
      warning.replaceChildren(message,recheck)
      return false
    }
    disposeReview=preview({body,footer,discard,draft,uuid,steps:target?.steps??steps,current,
      insert:(nodes,original)=>{close();insert(nodes,original)}})
    heading.textContent='录制预览'
    dialog.classList.add('mr-preview')
  }
  function release(){
    if(receipt&&id)record('discard',{id,receipt}).catch(()=>notify('未确认清除内存副本，保留期结束后自动失效。'))
    id=null
  }
  function offerSave(){
    const hint=h('small','','首次生成后 60 秒内可保存原始事件、文字和画面。整理结果不保存。')
    const save=button('record-save-draft','保存原始草稿',async()=>{
      save.disabled=true
      warning.textContent=''
      try{
        const result=await archive('save',{id,receipt})
        if(!dialog.open)return
        clearTimeout(timer)
        stored=true
        release()
        hint.textContent='已保存本机草稿 '+result.id.slice(0,12)+'，可从录制窗口取回或删除。'
      }catch(error){
        warning.textContent=detail(error)+' 未确认保存时，请先查本机草稿。'
        save.disabled=!id
      }
    })
    timer=setTimeout(()=>{
      id=null
      save.disabled=true
      hint.textContent='内存副本已过期，仍可整理和插入当前预览。'
    },60000)
    body.prepend(h('div','mr-line mr-draft-info',save,hint))
  }
  async function browse(){
    heading.textContent='本机录制草稿'
    body.replaceChildren()
    footer.replaceChildren(discard,button('record-list-refresh','刷新列表',browse))
    async function apply(action,id){
      body.inert=footer.inert=true
      warning.textContent=''
      try{
        const result=await archive(action,{id})
        if(!dialog.open)return
        if(action==='remove')return await browse()
        stored=true
        for(const event of result.draft.events)event.selected=false
        reviewDraft(result.draft)
        body.prepend(h('p','mr-note mr-draft-info','已取回本机草稿，请逐条核对后勾选。插入后仍保留原件。'))
      }catch(error){
        warning.textContent=detail(error)+' 操作未确认，请刷新列表核对。'
      }finally{body.inert=footer.inert=false}
    }
    const seq=++revision
    warning.textContent=''
    try{
      const {items,bytes,limit,countLimit}=await request('macro.recordingDrafts',{})
      if(!dialog.open||seq!==revision)return
      body.append(h('p','','已保存 '+items.length+' / '+countLimit+' 份，使用 '+bytes+' / '+limit+' 字节。读取和永久删除均须确认。'))
      for(const {id,saved,bytes} of items){
        const title=h('span','',new Date(saved*1000).toLocaleString()+' · '+bytes+' 字节 · '+id.slice(0,12))
        title.title=id
        body.append(h('div','mr-line',title,button('record-read','取回预览',()=>apply('read',id)),
          button('record-remove','永久删除',()=>apply('remove',id))))
      }
    }catch(error){if(seq===revision)warning.textContent=detail(error)}
  }
  async function setup(){
    body.replaceChildren(h('p','','正在读取录制选项…'))
    footer.replaceChildren(discard)
    try{
      const opts=await record('options')
      if(!dialog.open)return
      receipt=opts.draftReceipt===true?crypto.randomUUID():undefined
      canControl=controls.checked=!!opts.controls
      canSwitch=switches.checked=!!opts.switch
      choices.text.disabled=!opts.text
      if(!opts.text)choices.text.parentElement.title='请启用控件树插件的填写控件工具'
      frames.disabled=!opts.frames
      if(opts.sources.length){
        sources.append(h('p','','插件事件源 · 勾选即允许本次轮询该工具。工作台不会向它发送按键或截图。'))
        for(const source of opts.sources){
          const check=field('source',source.title,'checkbox')
          check.value=source.id
          sources.append(h('label','',check,source.title,h('small','',source.plugin)))
        }
      }
      body.replaceChildren(scope,
        h('div','mr-line',target,refresh),conditions,precision,
        h('label','',h('strong','','录制精度'),fidelity),guidance,
        selection,contents,note,switchLabel,
        h('label','',controls,'优先识别控件',h('small','',opts.controls?'可在预览中改选坐标':'控件工具不可用')),
        h('label','',frames,'关键帧缩略图',h('small','',opts.frames?'可能含隐私，默认仅在本机预览':'截图工具不可用')),
        h('p','mr-consent','“全部录制”会勾选所有可用项，包括截图和插件事件源。仅本次有效，跳过已识别的密码框。'),
        sources)
      if(features.recordingDrafts)body.prepend(button('record-list','本机录制草稿',browse))
      scopes()
      footer.replaceChildren(h('small','','录制需持续提示。暂停新触发，已有宏继续运行，模拟输入可能被录入。'),discard,start)
    }catch(error){warning.textContent=detail(error)}
  }
  setup()

  function begin(){
    if(!target.value||target.selectedOptions[0].disabled||id)return
    const title=targets.get(target.value)?.title??target.selectedOptions[0].textContent
    id=uuid()
    heading.textContent='正在启动录制'
    discard.textContent='丢弃'
    warning.textContent=''
    const elapsed=h('strong','','00:00'),count=h('span','','0 条')
    count.dataset.role='record-count'
    const hint=h('p',''),targetLabel=h('div','mr-target',icon('screen'),h('span','',title))
    targetLabel.title=title
    const pause=button('record-pause','暂停',()=>command('pause',{paused:!paused}),'pause')
    const stop=button('record-stop','结束并预览',()=>command('stop'),'stop')
    stop.className='primary'
    body.replaceChildren(targetLabel,h('div','mr-clock',elapsed,count),hint)
    footer.replaceChildren(discard,pause,stop)
    let paused=false,stopRequested=false
    dismiss.title=dismiss.ariaLabel='结束并预览'
    stopCapture=()=>{
      if(stop.disabled)stopRequested=true
      else if(stop.isConnected)stop.click()
    }
    async function retrieve(){
      heading.textContent='正在生成预览'
      footer.replaceChildren(discard)
      const seq=++revision
      try{
        const draft=await record('draft',{id,receipt})
        if(seq!==revision||!dialog.open)return
        reviewDraft(draft)
        if(receipt&&features.recordingDrafts&&hasDraft)offerSave()
        else release()
      }catch(error){
        if(seq!==revision||!dialog.open)return
        hasDraft=true
        heading.textContent='录制已停止，预览未完成'
        warning.textContent=detail(error)
        footer.replaceChildren(discard)
        if(receipt)footer.append(h('small','','首次生成草稿后 60 秒内可重取，开始新录制后失效。'),
          button('record-retry-draft','重取草稿',retrieve))
      }
    }
    async function command(op,extra){
      clearTimeout(timer)
      // A click can supersede an in-flight status response.
      const seq=++revision
      if(op!=='status')pause.disabled=stop.disabled=true
      try{
        const state=await record(op,{id,...extra})
        if(seq!==revision||!dialog.open)return
        elapsed.textContent=duration(state.elapsedMs)
        count.textContent=state.count+' 条'
        targetLabel.lastChild.textContent=targetLabel.title=state.title||title
        if(state.error)warning.textContent=state.error
        if(state.done){
          stopCapture=null
          hasDraft=true
          dismiss.title=dismiss.ariaLabel='关闭'
          return retrieve()
        }
        paused=state.paused
        heading.textContent=state.stopping?'正在结束录制':paused?'录制已暂停':state.foreground?'正在录制':target.value==='foreground'?'等待切换到其他应用':'等待切换到目标窗口'
        pause.replaceChildren(icon(paused?'play':'pause'),paused?'继续':'暂停')
        pause.disabled=stop.disabled=state.stopping
        if(stopRequested&&!state.stopping){
          stopRequested=false
          return command('stop')
        }
        hint.textContent=(paused?'继续后切回目标窗口。':state.foreground?'返回工作台可暂停或结束录制。':'请切到目标窗口操作，返回这里结束录制。')+
          (state.stopKeys?.length?'可按 '+state.stopKeys.join('、')+' 急停。':state.emergency?'急停已启用，请在宏设置中核对按键。':'全局急停键不可用。')
        timer=setTimeout(()=>command('status'),400)
      }catch(error){
        if(seq!==revision||!dialog.open)return
        stopCapture=null
        dismiss.title=dismiss.ariaLabel='关闭'
        warning.textContent=detail(error)
        heading.textContent='录制未完成'
        footer.replaceChildren(discard)
        if(id){
          try{await record('discard',{id,receipt});id=null}
          catch{warning.textContent+=' 未确认录制已停止，请点丢弃重试。'}
        }
      }
    }
    command('start',{receipt,title,selector,precision:fidelity.value,precise:precise.checked,windowId:target.value,controls:!controls.disabled&&controls.checked,frames:frames.checked,
      content:{...Object.fromEntries(Object.entries(choices).map(([key,input])=>[key,input.checked])),switch:!switches.disabled&&switches.checked},
      sources:[...sources.querySelectorAll('input:checked')].map(check=>check.value)})
  }
}

function describeVariant({source,step}){
  const a=step.args
  if(source==='plugin')return JSON.stringify(a)
  if(source==='window')return windowLabel(a.window_id.$window)
  if(source==='text')return (a.name||a.automation_id)+' · '+(a.value?JSON.stringify(a.value):'清空')
  if(source!=='input'&&source!=='screen')return actionSummary(step)
  if(Array.isArray(a.events))return actionSummary(step)
  const button={left:'左键',right:'右键',middle:'中键'}[a.button]
  const position=a.to_x!=null?'('+(a.from_x??a.x)+', '+(a.from_y??a.y)+') → ('+a.to_x+', '+a.to_y+')':
    a.x!=null?'('+a.x+', '+a.y+')':''
  const key=a.key?[...a.modifiers||[],a.key].join(' + '):''
  const wheel=a.steps?(a.axis==='horizontal'?'水平':'垂直')+' '+a.steps+' 格':''
  const ms=a.hold_ms||a.duration_ms
  return [a.mode==='background'&&'后台',key,button,wheel,position,ms&&ms+' ms',windowLabel(a.window_id?.$window)||(source==='screen'?'屏幕坐标':'当前前台')].filter(Boolean).join(' · ')
}

export function preview({body,footer,discard,draft,uuid,steps=[],names=recordingNames(steps),insert,current=()=>true}){
  const tools=recordingTools()
  const playback=field('playback','回放方式')
  playback.add(new Option('原始方式','original'))
  playback.add(new Option('后台回放','background'))
  const warning=h('p','mr-note')
  let closeTimeline
  const timeline=button('record-timeline','时间轴',()=>review.commit((nodes,original,valid)=>{
    closeTimeline=openTimeline({steps:nodes,name:'录制预览',recording:true,branches,stepTitle,
      apply:next=>valid()&&insert(next,original)})
  }),'clock')
  const wait=tools.find(s=>s.plugin==='rmt-basic'&&s.rawName==='wait')
  const timing=field('timing','动作间隔'),fixed=field('fixed','固定间隔（毫秒）','number')
  timing.add(new Option('保留间隔','keep'))
  timing.add(new Option('忽略间隔','ignore'))
  timing.add(new Option('固定间隔','fixed'))
  fixed.min=1
  fixed.max=wait?.parameters?.properties?.milliseconds?.maximum||10000
  fixed.value=300
  fixed.required=true
  const delay=h('label','',fixed,'毫秒')
  const list=h('div','mr-list'),total=h('span'),submit=button('record-insert','插入到末尾',()=>review.commit())
  submit.className='primary'
  const rows=draft.events.map(({event,gapMs,gapsWithoutGestureMs,variants,frame,note,selected},i)=>{
    const check=field('selected','插入第 '+(i+1)+' 条','checkbox')
    check.checked=!!selected&&!!variants.length
    check.disabled=!variants.length
    check.oninput=check.onchange=update
    const choice=field('variant','第 '+(i+1)+' 条的转换方案')
    const summary=h('div','mr-summary')
    const action=h('div','mr-action')
    const background=variants.map(v=>backgroundVariant(v,tools))
    const interval=h('small','mr-gap')
    const entry={check,choice,event,gapMs,gapsWithoutGestureMs,variants,frame,interval}
    entry.refresh=()=>{
      const back=playback.value==='background'
      const active=back?background:variants
      entry.variants=active
      const current=active[choice.value]
      if(!current&&!check.disabled){
        entry.saved=check.checked
        check.checked=false
      }else if(current&&check.disabled){
        check.checked=!!entry.saved
      }
      check.disabled=!current
      if(variants.length){
        const original=variants[choice.value]
        summary.textContent=current?(describeVariant(current)||current.step.title||current.step.rawName):
          '后台不支持，已排除 · '+(describeVariant(original)||original.label)
        summary.title=summary.textContent
        summary.dataset.source=(current||original).source
        summary.classList.toggle('mr-excluded',!current)
      }
    }
    if(variants.length){
      for(const [index,v] of variants.entries())choice.add(new Option(v.label,index))
      choice.oninput=choice.onchange=()=>{entry.refresh();update()}
      entry.refresh()
      action.append(variants.length>1?choice:h('span','',variants[0].label),summary)
    }else action.append('没有可插入的动作')
    if(event)action.append(h('details','',h('summary','','查看原始录制事件'),h('pre','',JSON.stringify(event,null,2))))
    if(note)action.append(h('small','mr-note',note))
    const row=h('div','mr-event',check,h('span','mr-index',String(i+1)))
    if(frame?.startsWith('data:image/png;base64,')){
      const image=h('img')
      image.src=frame
      image.alt='第 '+(i+1)+' 条关键帧'
      row.append(image)
    }
    row.append(action,interval)
    list.append(row)
    entry.row=row
    return entry
  })
  if(!rows.length)list.append(h('p','','没有录到操作。请确认目标窗口在前台，再重新录制。'))
  body.replaceChildren(...draft.warnings.map(text=>h('p','mr-note',text)),
    h('div','mr-line mr-playback',total,playback,timing,delay),warning,list)
  if(!wait){
    timing.value='ignore'
    timing.disabled=true
    body.prepend(h('p','mr-note','等待工具不可用，只能忽略间隔。'))
  }
  const hint=h('small')
  footer.replaceChildren(hint,discard,timeline,submit)
  const review=organizer({list,rows,tools,names,steps,uuid,submit,timeline,hint,insert,describeVariant,current})
  playback.oninput=playback.onchange=()=>{
    rows.forEach(entry=>entry.refresh())
    update()
  }
  timing.oninput=timing.onchange=fixed.oninput=update
  update()
  return ()=>{closeTimeline?.();review.dispose()}
  function update(){
    const count=rows.filter(row=>row.check.checked).length
    total.textContent='已选 '+count+' / '+rows.length+' 条'
    warning.hidden=playback.value!=='background'
    if(!warning.hidden){
      const skipped=rows.filter(r=>r.check.disabled).length
      warning.textContent='后台仅使用指定窗口消息或控件操作。目标应用可能忽略消息或自行激活。已排除 '+skipped+' 条不支持的动作，请核对后插入。'
    }
    delay.hidden=timing.value!=='fixed'
    review.update(delay.hidden?timing.value:fixed.checkValidity()?fixed.valueAsNumber:null)
  }
}
