import {h} from '../../sdk/core.js'
import {windowLabel} from './window.js'
import {argumentSizeIssue} from './fields.js'
import {assistant} from './bridge.js'
import {detail} from '../../sdk/workspace.js'
import {button,validate} from './steps.js'
import {candidates,gap,materialize,selected,recordingChoices} from './organize-rules.js'

// Construct a fresh, minimal payload. Never serialize the draft, alternative
// arguments, suggestion descriptions or the original images by default.
function contextFor(events,offers,timing,includeDetails,includeControls){
  const aliases=new Map()
  return {
    events:events.map((row,i)=>{
      const {index,step,source,variants}=row
      const args=step.args,window=args.window_id?.$window
      const event={index,action:step.rawName,source,gapMs:i?gap(row,timing):0}
      if(source==='screen'&&args.action)event.action+='.'+args.action
      if(window){
        const key=JSON.stringify(window)
        if(!aliases.has(key))aliases.set(key,'W'+(aliases.size+1))
        event.window=includeDetails?windowLabel(window):aliases.get(key)
      }
      if(includeDetails)event.detail=JSON.stringify(args)
      if(includeControls){
        const control=variants.find(v=>v.source==='control'||v.source==='text')
        if(control){
          const {name,automation_id,control_type,parent_name,parent_id}=control.step.args
          event.control=JSON.stringify({name,automation_id,control_type,parent_name,parent_id})
        }
      }
      return event
    }),
    candidates:offers.map(({id,kind,start,end,title})=>({id,kind,start,end,title}))
  }
}

function option(role,label){
  const input=h('input')
  input.type='checkbox'
  input.dataset.role='organize-'+role
  return {input,label:h('label','',input,label)}
}

export function organizer({list,rows,tools,names,steps,uuid,submit,timeline,hint,insert,describeVariant}){
  const dialog=list.closest('dialog'),modes=h('div','mr-modes'),panel=h('section','mr-review')
  const layout=h('div','mr-layout'),result=h('div','mr-result'),status=h('p','mr-review-status')
  status.role='status'
  list.before(modes,layout)
  layout.append(list,panel)
  modes.hidden=!rows.length
  const controls=option('controls','包含控件标识')
  const details=option('details','包含完整动作参数（含窗口标题和输入内容）')
  const images=option('frames','包含关键帧')
  const destination=h('p'),send=button('organize-send','发送并整理',run)
  const stop=button('organize-cancel','取消整理',()=>{cancel();refresh('已取消整理。')})
  const external=h('div','mr-external',destination,
    h('p','','默认仅发送勾选项的动作类型、来源、间隔、窗口代号和候选列表。'),
    controls.label,details.label,images.label,h('div','mr-send',send,stop))
  panel.append(external,status,result)
  let mode='raw',service,options,job,preview,events=[],offers=[],timing
  const accepted=new Set()
  const tabs=new Map()
  function tab(id,label){
    const b=button('organize-'+id,label,()=>{
      if(mode===id)return
      cancel()
      mode=id
      controls.input.checked=details.input.checked=images.input.checked=false
      refresh()
    })
    tabs.set(id,b)
    modes.append(b)
  }
  tab('raw','原始录制')
  tab('local','本地整理')
  if(rows.length)assistant('organize').then(api=>{
    if(!dialog.open)return
    service=api
    options=api.settings
    if(options.unavailable&&mode==='raw')hint.textContent=options.unavailable+' 仍可选择本地整理。'
    for(const p of options.plugins)tab(p.id,p.title+' · '+p.plugin)
  },e=>{
    if(dialog.open&&mode==='raw')hint.textContent=(e.detail||e.message||detail(e))+' 仍可选择本地整理。'
  })

  function cancel(){
    const id=job||preview?.id
    if(id)service.cancel(id).catch(()=>{})
    job=preview=null
    panel.inert=false
  }
  function footer(){
    submit.disabled=!events.length||timing===null||!!job
    if(timeline)timeline.disabled=submit.disabled
    hint.textContent=accepted.size?'已采纳 '+accepted.size+' 条建议，将插入整理后的步骤':'仅插入勾选的原始动作，不会立即运行'
    submit.textContent=accepted.size?'插入整理结果':'插入到末尾'
  }
  function refresh(message){
    accepted.clear()
    footer()
    for(const [id,b] of tabs)b.ariaPressed=String(mode===id)
    dialog.classList.toggle('mr-reviewing',mode!=='raw')
    panel.hidden=mode==='raw'
    result.replaceChildren()
    if(panel.hidden)return
    const local=mode==='local'
    external.hidden=local
    stop.hidden=!job
    send.hidden=!!job
    const valid=events.length&&timing!==null
    offers=valid?candidates(events,tools,names,timing,steps):[]
    status.textContent=message||(!valid?'请先勾选动作并核对间隔。':'')
    if(local){
      if(valid)show(offers.map(c=>({id:c.id})))
      return
    }
    const plugin=options?.plugins.find(p=>p.id===mode)
    destination.textContent=plugin?.destination||'整理插件 · '+plugin.title+'（'+plugin.plugin+'）'
    controls.label.hidden=!events.some(e=>e.variants.some(v=>v.source==='control'||v.source==='text'))
    images.label.hidden=!plugin?.images||!events.some(e=>rows[e.index-1].frame)
    send.disabled=!valid||!plugin
    if(valid&&plugin){
      const context=contextFor(events,offers,timing,details.input.checked,controls.input.checked)
      const issue=argumentSizeIssue(plugin,{context})
      if(issue){
        send.disabled=true
        status.textContent=issue+'。请减少勾选项或关闭详情，也可以切换到本地整理。'
      }
    }
    send.textContent=plugin?.destination?'发送并整理':'交给插件整理'
  }
  function show(suggestions,summary){
    status.textContent=(summary?'操作意图 · '+summary+'\n':'')+
      (!suggestions.length?'没有合适的建议，保留原始动作。':'共 '+suggestions.length+' 条建议。修改录制选项会重置建议。')
    const available=new Map(offers.map(c=>[c.id,c]))
    const cards=[]
    function paint(){
      for(const {c,card,toggle} of cards){
        const on=accepted.has(c)
        const conflict=!on&&[...accepted].some(a=>a.start<=c.end&&a.end>=c.start)
        toggle.disabled=conflict
        toggle.textContent=on?'撤销':conflict?'已重叠':'采纳'
        toggle.title=conflict?'请先撤销同一段的其他建议':''
        card.classList.toggle('adopted',on)
      }
      footer()
    }
    for(const {id,reason} of suggestions){
      const c=available.get(id)
      const range=c.start===c.end?String(c.start):c.start+'–'+c.end
      const locate=button('organize-locate','第 '+range+' 条',()=>{
        const row=rows[c.start-1].row
        row.scrollIntoView({block:'nearest'})
        row.querySelector('input').focus({preventScroll:true})
      })
      const toggle=button('organize-accept','采纳',()=>{
        if(accepted.has(c))accepted.delete(c)
        else accepted.add(c)
        paint()
      })
      const before=rows[c.start-1]
      const original=describeVariant(before.variants[before.choice.value])
      const card=h('article','mr-proposal',h('header','',locate,h('strong','',c.title),toggle),
        h('p','mr-before',original,c.start===c.end?'':' 等 '+(c.end-c.start+1)+' 条'),
        h('p','mr-after','→ '+c.after),h('p','',reason||c.reason))
      cards.push({card,c,toggle})
      result.append(card)
    }
    paint()
  }
  async function run(){
    if(job||send.disabled)return
    cancel()
    const id=job=uuid()
    refresh('正在整理…')
    const context=contextFor(events,offers,timing,details.input.checked,controls.input.checked)
    const frames=!images.label.hidden&&images.input.checked?
      events.map(({index})=>({index,image:rows[index-1].frame})).filter(f=>f.image):[]
    try{
      const data=await service.execute({id,provider:mode,context,frames})
      if(job===id){
        if(data.adopt)preview={id,adopt:data.adopt}
        show(data.suggestions,data.summary)
      }
    }catch(e){
      if(job===id)status.textContent=detail(e)+' 可切换到本地整理。'
    }finally{
      if(job===id){
        job=null
        stop.hidden=true
        send.hidden=false
        footer()
      }
    }
  }
  controls.input.onchange=details.input.onchange=images.input.onchange=()=>{cancel();refresh()}
  return {
    update(value){
      cancel()
      timing=value
      events=selected(rows)
      for(const row of rows)if(!row.check.checked)row.interval.textContent=''
      for(const [i,event] of events.entries()){
        const label=rows[event.index-1].interval
        const text=i&&timing!==null?'+'+gap(event,timing)+' ms':''
        if(label.textContent!==text)label.textContent=text
      }
      refresh()
    },
    dispose:cancel,
    async commit(apply=insert){
      if(submit.disabled)return
      const current=preview
      try{
        let choices=[...accepted]
        if(choices.length&&mode!=='local'){
          if(!current)throw Error('建议已过期，请重新整理。')
          job=current.id
          panel.inert=true
          footer()
          const ids=choices.map(c=>c.id)
          const resolved=await current.adopt(ids)
          if(!dialog.open||job!==current.id||current!==preview)return
          choices=recordingChoices(events,choices,resolved)
        }
        const nodes=materialize(events,choices,tools,uuid,timing,steps)
        if(choices.length){
          const invalid=validate(nodes,new Map())
          if(invalid)throw Error(invalid.msg)
        }
        apply(nodes,choices.length?materialize(events,[],tools,uuid,timing):null)
      }catch(e){
        if(dialog.open&&(!current||preview===current))dialog.querySelector('.mt-error').textContent=e.detail||e.message||detail(e)
      }finally{
        if(current&&preview===current&&job===current.id){
          job=preview=null
          panel.inert=false
          if(dialog.open)refresh('如需更改选择，请重新整理。')
        }
      }
    }
  }
}
