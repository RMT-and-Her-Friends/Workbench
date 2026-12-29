import {h,icon} from '../../sdk/core.js'
import {branches as children} from './action-links.js'

const integer=(v,min,max)=>Number.isInteger(v)&&v>=min&&v<=max
const mouse=new Set(['move','button_down','button_up','scroll'])
const labels={key_down:'按下',key_up:'松开',button_down:'按下',button_up:'松开',move:'移动',scroll:'滚轮'}
const buttonName={left:'左键',right:'右键',middle:'中键'}
const eventName=e=>[labels[e.action],typeof e.key==='string'?e.key:buttonName[e.button],e.action==='scroll'&&Number.isInteger(e.steps)?e.steps+' 格':''].filter(Boolean).join(' ')

// Derive the selected held interval from edges. Editing either edge must
// leave all intervening inputs (including simultaneous presses) in place.
function heldInterval(events,index){
  const e=events[index]
  const key=e.action.startsWith('key_')?'key':'button'
  if(typeof e[key]!=='string')return
  const direction=e.action.endsWith('_down')?1:-1
  for(let i=index+direction;events[i];i+=direction){
    const other=events[i]
    if(other[key]!==e[key])continue
    if(other.action!==e.action)return [Math.min(e.at_ms,other.at_ms),Math.max(e.at_ms,other.at_ms)]
    break
  }
}

// Only expose literal fields owned by the two built-in tools. A binding,
// incomplete field draft or unknown plugin must never become a numeric default.
export function timelineInfo(step,index=0){
  const fields=[],points=[],info={fields,points}
  if(step.kind!=='tool'||Object.keys(step.drafts??{}).length)return info
  const {args:a,rawName:name}=step
  function field(key,label,min,max,fallback,owner=a){
    const value=Object.hasOwn(owner,key)?owner[key]:fallback
    if(!integer(value,min,max))return
    fields.push({owner,key,label,min,max,value,fallback})
    return value
  }
  if(step.plugin==='rmt-basic'&&step.server==='basic'&&name==='wait'){
    info.duration=field('milliseconds','等待间隔',1,10000)
    return info
  }
  if(step.plugin!=='rmt-input'||step.server!=='input')return info
  const screen=name==='screen_mouse'||name==='screen_track'
  const relative=name==='move_mouse'&&a.relative===true
  const min=screen||relative?-2147483648:0
  function point(prefix='',label='',owner=a,i=0){
    const x=owner[prefix+'x'],y=owner[prefix+'y']
    if(!integer(x,min,2147483647)||!integer(y,min,2147483647))return
    info.space=screen?'屏幕坐标':relative?'相对位移':'窗口客户区坐标'
    points.push({x,y,i})
    if(i===index){
      field(prefix+'x',label+'X',min,2147483647,undefined,owner)
      field(prefix+'y',label+'Y',min,2147483647,undefined,owner)
    }
  }
  if(name==='screen_track'||name==='input_track'){
    const list=a.events
    if(!Array.isArray(list)||!integer(list.length,1,512)||!list[index]||
      list.some((e,i)=>!e||typeof e.action!=='string'||!Object.hasOwn(labels,e.action)||!integer(e.at_ms,i?list[i-1].at_ms:0,i?10000:0)))return info
    info.events=list
    info.held=heldInterval(list,index)
    info.duration=list.at(-1).at_ms
    field('at_ms','片段内时间',index?list[index-1].at_ms:0,index?list[index+1]?.at_ms??10000:0,undefined,list[index])
    for(const [i,e] of list.entries())if(mouse.has(e.action))point('','',e,i)
    return info
  }
  if(['press_key','click_window','key_chord'].includes(name)){
    const count=a.count===undefined?1:a.count
    const gap=a.interval_ms===undefined?0:a.interval_ms
    const hold=field('hold_ms','每次按住',0,5000,0)
    if(integer(count,1,32)&&integer(gap,0,1000)&&hold!==undefined){
      if(count>1)field('interval_ms','重复间隔',0,1000,0)
      info.duration=count*hold+(count-1)*gap
      if(info.duration>10000)info.error='重复操作的总时长不能超过 10 秒。'
    }
    if(name==='click_window')point()
  }else if(name==='drag_mouse'||screen&&a.action==='drag'){
    info.duration=field('duration_ms','拖动时长',screen?0:1,5000,300)
    point(screen?'':'from_','起点 ')
    point('to_','终点 ')
  }else if(name==='move_mouse'||name==='scroll_mouse'||screen&&['move','click','scroll'].includes(a.action)){
    info.duration=name==='move_mouse'||a.action==='click'?
      field('duration_ms',a.action==='click'?'按住时长':'移动时长',0,5000,0):0
    point()
  }
  return info
}

// Preserve step identities (including expansion bookmarks) in the editor.
// Recording instead inserts the detached draft directly.
export function timelineDraft(steps){
  const draft=structuredClone(steps),snapshot=JSON.stringify(steps)
  const changed=new Map(),sources=new Map()
  function pair(list,copy){
    for(const [i,step] of list.entries()){
      const node=copy[i]
      sources.set(node,step)
      const nested=children(node)
      for(const [key,body] of Object.entries(children(step)))pair(body,nested[key])
    }
  }
  pair(steps,draft)
  function set(step,field,value){
    const {key,min,max,owner,fallback}=field
    if(!integer(value,min,max))return false
    const source=sources.get(step)
    if(value===fallback&&!Object.hasOwn(source.args,key))delete owner[key]
    else owner[key]=value
    if(JSON.stringify(step.args)===JSON.stringify(source.args))changed.delete(step)
    else changed.set(step,source)
    return true
  }
  function update(){
    for(const [step,source] of changed)source.args=step.args
  }
  return {draft,changed,set,update,current:()=>JSON.stringify(steps)===snapshot}
}

// Each branch has its own origin. After a dynamic action the next run of
// fixed durations is relative to that action's return, never an absolute ETA.
export function layoutTimeline(rows){
  const offsets=[]
  let extent=1
  // Plain groups execute in sequence. A conditional inside a group still
  // makes that group's end time unknown.
  const durations=new Map()
  for(let i=rows.length-1;i>=0;i--){
    const row=rows[i],{step}=row
    if(!step)continue
    row.duration=row.info.duration
    if(row.disabled||step.kind==='comment')row.duration=0
    else if(step.kind==='group'){
      row.duration=0
      for(const child of step.body){
        const duration=durations.get(child)
        if(duration===undefined){row.duration=undefined;break}
        row.duration+=duration
      }
    }
    durations.set(step,row.duration)
  }
  for(const row of rows){
    const {depth,step}=row
    if(!step){offsets[depth]=0;continue}
    row.start=offsets[depth]||0
    if(row.duration===undefined){
      offsets[depth]=0
    }else{
      offsets[depth]=row.start+row.duration
      extent=Math.max(extent,offsets[depth])
    }
  }
  return extent
}

function button(role,label,click){
  const el=h('button','',label)
  el.type='button'
  el.dataset.role='timeline-'+role
  el.onclick=click
  return el
}
function pathPreview(points,selected,select){
  const svg=(tag,attrs)=>{
    const el=document.createElementNS('http://www.w3.org/2000/svg',tag)
    for(const [k,v] of Object.entries(attrs))el.setAttribute(k,v)
    return el
  }
  const image=svg('svg',{viewBox:'0 0 300 134',class:'tl-path','aria-label':'鼠标轨迹'})
  const xs=points.map(p=>p.x),ys=points.map(p=>p.y)
  const x0=Math.min(...xs),y0=Math.min(...ys),w=Math.max(...xs)-x0,h=Math.max(...ys)-y0
  const scale=Math.min(276/(w||1),110/(h||1))
  const coords=points.map(p=>[150+(p.x-x0-w/2)*scale,67+(p.y-y0-h/2)*scale])
  image.append(svg('polyline',{points:coords.join(' ')}))
  let active
  for(const [j,{x,y,i}] of points.entries()){
    const [cx,cy]=coords[j],current=i===selected
    const dot=svg('circle',{cx,cy,r:current?5:3,class:current?'current':''})
    const title=svg('title',{})
    title.textContent='('+x+', '+y+')'
    dot.append(title)
    if(select)dot.onclick=()=>select(i)
    if(current)active=dot
    image.append(dot)
  }
  if(active)image.append(active)
  return image
}

export function openTimeline({steps,name,branches,stepTitle,apply,recording=false}){
  const model=timelineDraft(steps),rows=[]
  const dialog=h('dialog'),title=h('h2','','时间轴'),list=h('div','tl-list'),panel=h('div','tl-panel')
  const warning=h('p','tl-error'),state=h('small'),ok=button('apply',recording?'插入到末尾':'应用修改',commit)
  dialog.id='macro-timeline'
  title.id='tl-title'
  dialog.setAttribute('aria-labelledby',title.id)
  warning.role='alert'
  ok.className='primary'
  const exit=button('close',icon('close'),close)
  exit.ariaLabel='关闭时间轴'
  dialog.append(h('div','dialog-title',title,h('span','',name),exit),
    h('p','tl-hint','按步骤顺序显示设定时长。分支单独计时，动态步骤结束后重新从 0 计时。'),
    h('div','tl-body',list,panel),warning,
    h('footer','',state,button('cancel',recording?'返回预览':'取消',close),ok))
  let current,stale=false
  function close(){dialog.close();dialog.remove()}
  dialog.onclose=()=>dialog.remove()
  function commit(){
    if(ok.disabled)return
    if(!model.current()||apply(model.draft,model.update)===false){
      stale=true
      paint()
      return
    }
    close()
  }
  function visit(nodes,prefix='',depth=0,muted=false){
    for(const [i,step] of nodes.entries()){
      const order=prefix+(i+1),disabled=muted||step.disabled
      const key=step.plugin==='rmt-input'&&step.server==='input'&&['press_key','key_chord'].includes(step.rawName)
        &&typeof step.args?.key==='string'?step.args.key:''
      const label=order+'  '+stepTitle(step)+(key?' · '+key:'')
      const row={step,depth,disabled,label,info:timelineInfo(step)}
      const b=button('row',h('span','tl-label',label),()=>show(row))
      b.dataset.stepId=step.id
      b.className='tl-row'
      b.title=label
      b.style.setProperty('--depth',Math.min(depth,6))
      row.bar=h('i')
      row.ms=h('span','tl-time')
      row.button=b
      b.append(h('span','tl-rail',row.bar),row.ms)
      list.append(b)
      rows.push(row)
      for(const branch of branches(step)){
        const header=h('div','tl-branch',branch.label,branch.steps.length?'':' · 空')
        header.style.setProperty('--depth',Math.min(depth,6))
        list.append(header)
        rows.push({depth:depth+1})
        visit(branch.steps,order+branch.suffix,depth+1,disabled)
      }
    }
  }
  function paint(){
    const extent=layoutTimeline(rows)
    for(const row of rows){
      if(!row.step)continue
      const {button:b,ms,bar,start,duration}=row
      b.ariaPressed=String(row===current)
      b.classList.toggle('tl-edited',model.changed.has(row.step))
      b.classList.toggle('tl-muted',!!row.disabled)
      bar.className=duration===undefined?'tl-dynamic':''
      bar.style.left=100*start/extent+'%'
      bar.style.width=100*(duration||0)/extent+'%'
      const text=row.disabled?'已禁用':row.step.kind==='comment'?'注释':duration===undefined?'动态':duration+' ms'
      if(ms.textContent!==text)ms.textContent=text
      if(duration!==undefined)bar.parentElement.title=start+' – '+(start+duration)+' ms'
    }
    state.textContent=model.changed.size?'已修改 '+model.changed.size+' 步':recording?'插入后不会立即运行':'选择步骤调整时间或坐标'
    const invalid=panel.querySelector(':invalid')
    warning.textContent=stale?'宏状态已变化，请关闭后重新打开时间轴。':invalid?'请输入 '+invalid.min+' 至 '+invalid.max+' 的整数。':
      current?.info.error&&model.changed.has(current.step)?current.info.error:''
    ok.disabled=!!warning.textContent||!steps.length||!recording&&!model.changed.size
  }
  function show(row,index=0){
    if(warning.textContent&&current){
      panel.querySelector(':invalid')?.focus()
      return
    }
    current=row
    const {step,label}=row
    const info=row.info=timelineInfo(step,index)
    const {events,fields}=info
    panel.replaceChildren(h('strong','',label))
    let choice,marks,interval,summary
    function select(i){
      if(warning.textContent)choice.value=index
      show(row,i)
    }
    function drag(e,i){
      if(e.button!==0||warning.textContent)return
      e.preventDefault()
      const width=e.currentTarget.parentNode.getBoundingClientRect().width
      const start=events[i].at_ms,scale=Math.max(1,row.info.duration)/width
      if(i!==index)select(i)
      const input=panel.querySelector('[data-role=timeline-at_ms]')
      if(input.disabled)return
      panel.setPointerCapture(e.pointerId)
      function move(value){
        input.value=Math.max(Number(input.min),Math.min(Number(input.max),value))
        input.oninput()
      }
      panel.onpointermove=event=>{
        if(event.pointerId===e.pointerId)move(start+Math.round((event.clientX-e.clientX)*scale))
      }
      panel.onpointercancel=()=>move(start)
      panel.onlostpointercapture=()=>{panel.onpointermove=panel.onpointercancel=panel.onlostpointercapture=null}
    }
    function markers(){
      const {duration,held}=row.info
      const percent=ms=>100*ms/(duration||1)+'%'
      for(const [i,event] of events.entries())marks[i].style.left=percent(event.at_ms)
      interval.hidden=!held
      if(held){
        interval.style.left=percent(held[0])
        interval.style.width=percent(held[1]-held[0])
      }
      summary.textContent='0 – '+duration+' ms'+(held?' · 按住 '+(held[1]-held[0])+' ms':'')
      choice.options[index].text=(index+1)+' · '+eventName(events[index])+' · '+events[index].at_ms+' ms'
    }
    if(events){
      choice=h('select')
      choice.ariaLabel='轨迹事件'
      choice.dataset.role='timeline-event'
      for(const [i,e] of events.entries())choice.add(new Option((i+1)+' · '+eventName(e)+' · '+e.at_ms+' ms',i))
      choice.value=index
      choice.onchange=()=>select(Number(choice.value))
      marks=events.map((event,i)=>{
        const mark=h('i',i===index?'current':'')
        mark.onpointerdown=e=>drag(e,i)
        mark.title=eventName(event)
        return mark
      })
      interval=h('span')
      summary=h('small')
      panel.append(choice,h('div','tl-events',interval,...marks),summary)
      markers()
    }
    const chart=h('div','tl-chart'),inputs=h('div','tl-fields')
    panel.append(inputs,chart)
    function draw(){
      const {points,space}=row.info
      if(points.length)chart.replaceChildren(h('small','',space+' · '+points.length+' 个点'),
        pathPreview(points,events?index:-1,events?select:null))
    }
    for(const field of fields){
      const {key,value,min,max}=field,time=key==='milliseconds'||key.endsWith('_ms')
      const input=h('input')
      input.type='number'
      input.required=true
      input.ariaLabel=field.label
      input.dataset.role='timeline-'+key
      input.min=min
      input.max=max
      input.value=value
      input.disabled=min===max
      const line=h('div',time?'tl-duration':'',h('label','',field.label+(time?' (ms)':''),input))
      let slider
      if(time&&min!==max){
        slider=h('input')
        slider.type='range'
        slider.ariaLabel='拖动调整'+field.label
        slider.dataset.role='timeline-slide-'+key
        slider.min=min
        slider.max=max
        slider.value=value
        slider.oninput=()=>{input.value=slider.value;input.oninput()}
        line.append(slider)
      }
      input.oninput=()=>{
        if(input.validity.valid&&model.set(step,field,input.valueAsNumber)){
          if(slider)slider.value=input.value
          row.info=timelineInfo(step,index)
          if(events&&time)markers()
          if(!time)draw()
        }
        paint()
      }
      inputs.append(line)
    }
    if(events)panel.append(h('p','','首个事件固定在 0 ms。拖动时间点可调整间隔，移动松开事件可改变按住时长。'))
    else if(!fields.length)panel.append(h('p','','此步骤没有可调整的固定时间或坐标。变量绑定和流程结构保留在步骤编辑器中。'))
    draw()
    paint()
  }
  visit(model.draft)
  if(rows.length)show(rows.find(row=>row.info?.fields.length&&!row.disabled)??rows[0])
  else{list.append(h('p','','请先添加步骤。'));paint()}
  document.body.append(dialog)
  dialog.showModal()
  current?.button.scrollIntoView({block:'nearest'})
  return close
}
