import {h,icon} from '../dom.js'
import {request} from '../protocol.js'
import {detail,notify,tool} from '../ai/controls.js'
import {actionSummary,button,macroTools,toolNode} from './steps.js'

const record=(op,params)=>request('macro.record',{op,...params})
let closeSession
export const discardRecording=()=>closeSession?.()
window.addEventListener('pagehide',discardRecording)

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

export function recordMacro({name,uuid,windows,stopPicker,insert}){
  const dialog=h('dialog'),heading=h('h2','','录制宏')
  dialog.id='macro-record'
  heading.id='mr-heading'
  dialog.setAttribute('aria-labelledby',heading.id)
  const title=h('span','',name)
  title.title=name
  const body=h('div','mr-body'),footer=h('footer'),warning=h('p','mt-error')
  warning.role='alert'
  const discard=button('record-discard','取消',close)
  dialog.append(h('div','dialog-title',heading,title,tool('close','关闭并丢弃',close)),
    body,h('div','mt-approval'),warning,footer)
  document.body.append(dialog)
  dialog.showModal()
  let id,timer,revision=0
  function close(){
    if(closeSession!==close)return
    closeSession=null
    clearTimeout(timer)
    stopPicker()
    dialog.close()
    for(const image of body.querySelectorAll('img'))image.removeAttribute('src')
    body.replaceChildren()
    footer.replaceChildren()
    dialog.remove()
    if(id)return record('discard',{id}).catch(error=>notify('未确认录制已停止。'+detail(error)))
  }
  closeSession=close
  dialog.onclose=close
  dialog.oncancel=event=>{event.preventDefault();close()}

  const target=field('window','录制范围')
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
    switches.disabled=!follow||!canSwitch
    controls.disabled=!choices.click.checked||!canControl
    controls.parentElement.hidden=!choices.click.checked
    start.disabled=!target.value||!(contents.querySelector(':checked')||sources.querySelector(':checked')||!switches.disabled&&switches.checked)
    const plain=choices.ordinary.checked,text=choices.text.checked
    note.textContent=[
      plain&&!text?'普通按键包含字母、数字、空格和标点。':'',
      text?'可定位的输入框会记录修改后的完整内容。':'',
      plain&&text?'这时不重复记录普通按键。':'',
      plain||text?'插入后会保存到宏库，请勿输入敏感信息。':''
    ].join('')
    note.hidden=!note.textContent
  }
  target.oninput=target.onchange=()=>{switches.checked=target.value==='foreground'&&canSwitch;update()}
  contents.onchange=sources.onchange=update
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
    const counts=new Map()
    for(const w of rows||[])counts.set(w.title,(counts.get(w.title)||0)+1)
    scopes()
    for(const w of rows||[]){
      if(!w.title?.trim()||!w.window_id)continue
      const why=counts.get(w.title)>1?'标题重复':w.minimized?'已最小化':''
      const option=new Option(w.title+(why?'（'+why+'）':''),w.window_id)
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
  async function setup(){
    body.replaceChildren(h('p','','正在读取录制选项…'))
    footer.replaceChildren(discard)
    try{
      const opts=await record('options')
      if(!dialog.open)return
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
        h('div','mr-line',target,refresh),
        selection,contents,note,switchLabel,
        h('label','',controls,'优先识别控件',h('small','',opts.controls?'可在预览中改选坐标':'控件工具不可用')),
        h('label','',frames,'关键帧缩略图',h('small','',opts.frames?'可能含隐私，仅保留在本机内存中':'截图工具不可用')),
        h('p','mr-consent','“全部录制”会勾选所有可用项，包括截图和插件事件源。仅本次有效，跳过已识别的密码框。'),
        sources)
      scopes()
      footer.replaceChildren(h('small','','录制期间暂停触发器'),discard,start)
    }catch(error){warning.textContent=detail(error)}
  }
  setup()

  function begin(){
    if(!target.value||target.selectedOptions[0].disabled||id)return
    const title=target.selectedOptions[0].textContent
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
    let paused=false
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
          heading.textContent='正在生成预览'
          footer.replaceChildren(discard)
          const draft=await record('draft',{id})
          id=null
          if(!dialog.open)return
          heading.textContent='录制预览'
          dialog.classList.add('mr-preview')
          preview({body,footer,discard,draft,uuid,insert:nodes=>{close();insert(nodes)}})
          return
        }
        paused=state.paused
        heading.textContent=state.stopping?'正在结束录制':paused?'录制已暂停':state.foreground?'正在录制':target.value==='foreground'?'等待切换到其他应用':'等待切换到目标窗口'
        pause.replaceChildren(icon(paused?'play':'pause'),paused?'继续':'暂停')
        pause.disabled=stop.disabled=state.stopping
        hint.textContent=(paused?'继续后切回目标窗口。':state.foreground?'返回工作台可暂停或结束录制。':'请切到目标窗口操作，返回这里结束录制。')+
          (state.emergency?'可按 Ctrl + Alt + End 急停。':'全局急停键不可用。')
        timer=setTimeout(()=>command('status'),400)
      }catch(error){
        if(seq!==revision||!dialog.open)return
        warning.textContent=detail(error)
        heading.textContent='录制未完成'
        footer.replaceChildren(discard)
        if(id){
          try{await record('discard',{id});id=null}
          catch{warning.textContent+=' 未确认录制已停止，请点丢弃重试。'}
        }
      }
    }
    command('start',{title,windowId:target.value,controls:!controls.disabled&&controls.checked,frames:frames.checked,
      content:{...Object.fromEntries(Object.entries(choices).map(([key,input])=>[key,input.checked])),switch:!switches.disabled&&switches.checked},
      sources:[...sources.querySelectorAll('input:checked')].map(check=>check.value)})
  }
}

function describeVariant({source,step}){
  const a=step.args
  if(source==='plugin')return JSON.stringify(a)
  if(source==='window')return a.window_id.$window
  if(source==='text')return (a.name||a.automation_id)+' · '+(a.value?JSON.stringify(a.value):'清空')
  if(source!=='input'&&source!=='screen')return actionSummary(step)
  const button={left:'左键',right:'右键',middle:'中键'}[a.button]
  const position=a.to_x!=null?'('+(a.from_x??a.x)+', '+(a.from_y??a.y)+') → ('+a.to_x+', '+a.to_y+')':
    a.x!=null?'('+a.x+', '+a.y+')':''
  const key=a.key?[...a.modifiers||[],a.key].join(' + '):''
  const wheel=a.steps?(a.axis==='horizontal'?'水平':'垂直')+' '+a.steps+' 格':''
  const ms=a.hold_ms||a.duration_ms
  return [key,button,wheel,position,ms&&ms+' ms',a.window_id?.$window||(source==='screen'?'屏幕坐标':'当前前台')].filter(Boolean).join(' · ')
}

function preview({body,footer,discard,draft,uuid,insert}){
  const wait=macroTools().find(s=>s.plugin==='rmt-basic'&&s.rawName==='wait'&&!s.blocked)
  const timing=field('timing','动作间隔'),fixed=field('fixed','固定间隔（毫秒）','number')
  timing.add(new Option('保留间隔','keep'))
  timing.add(new Option('忽略间隔','ignore'))
  timing.add(new Option('固定间隔','fixed'))
  fixed.min=1
  fixed.max=wait?.parameters?.properties?.milliseconds?.maximum||10000
  fixed.value=300
  fixed.required=true
  const delay=h('label','',fixed,'毫秒')
  const list=h('div','mr-list'),total=h('span'),submit=button('record-insert','插入到末尾',commit)
  submit.className='primary'
  const rows=draft.events.map(({gapMs,variants,frame,note,selected},i)=>{
    const check=field('selected','插入第 '+(i+1)+' 条','checkbox')
    check.checked=!!selected&&!!variants.length
    check.disabled=!variants.length
    check.oninput=check.onchange=update
    const choice=field('variant','第 '+(i+1)+' 条的转换方案')
    const summary=h('div','mr-summary')
    const action=h('div','mr-action')
    if(variants.length){
      for(const [index,v] of variants.entries())choice.add(new Option(v.label,index))
      const describe=()=>{
        const {step,source}=variants[choice.value]
        const info=describeVariant({source,step})
        summary.textContent=info||step.title||step.rawName
        summary.title=summary.textContent
        summary.dataset.source=source
      }
      choice.oninput=choice.onchange=describe
      describe()
      action.append(variants.length>1?choice:h('span','',variants[0].label),summary)
    }else action.append('没有可插入的动作')
    if(note)action.append(h('small','mr-note',note))
    const row=h('div','mr-event',check,h('span','mr-index',String(i+1)))
    if(frame?.startsWith('data:image/png;base64,')){
      const image=h('img')
      image.src=frame
      image.alt='第 '+(i+1)+' 条关键帧'
      row.append(image)
    }
    row.append(action,h('small','mr-gap',i?'+'+gapMs+' ms':''))
    list.append(row)
    return {check,choice,gapMs,variants}
  })
  if(!rows.length)list.append(h('p','','没有录到操作。请确认目标窗口在前台，再重新录制。'))
  body.replaceChildren(...draft.warnings.map(text=>h('p','mr-note',text)),
    h('div','mr-line',total,timing,delay),list)
  if(!wait){
    timing.value='ignore'
    timing.disabled=true
    body.prepend(h('p','mr-note','等待工具不可用，只能忽略间隔。'))
  }
  footer.replaceChildren(h('small','','仅插入勾选的动作，不会立即运行'),discard,submit)
  timing.oninput=timing.onchange=fixed.oninput=update
  update()
  function update(){
    const count=rows.filter(row=>row.check.checked).length
    total.textContent='已选 '+count+' / '+rows.length+' 条'
    delay.hidden=timing.value!=='fixed'
    submit.disabled=!count||(!delay.hidden&&!fixed.checkValidity())
  }
  function commit(){
    const nodes=[]
    let gap=0
    for(const row of rows){
      gap+=row.gapMs
      if(!row.check.checked)continue
      if(nodes.length&&timing.value!=='ignore'){
        let ms=timing.value==='keep'?gap:fixed.valueAsNumber
        // The basic wait tool has a per-step maximum. Preserve longer gaps.
        while(ms>0){
          const node=toolNode(wait,uuid())
          node.args.milliseconds=Math.min(ms,Number(fixed.max))
          nodes.push(node)
          ms-=node.args.milliseconds
        }
      }
      nodes.push({...row.variants[row.choice.value].step,id:uuid()})
      gap=0
    }
    insert(nodes)
  }
}
