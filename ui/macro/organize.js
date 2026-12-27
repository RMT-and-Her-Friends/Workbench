import {h} from '../dom.js'
import {windowLabel} from './window.js'
import {argumentSizeIssue} from './fields.js'
import {request} from '../protocol.js'
import {detail} from '../ai/controls.js'
import {button,validate} from './steps.js'
import {candidates,materialize} from './organize-rules.js'

function selected(rows){
  const result=[]
  let elapsed=0
  for(const [i,row] of rows.entries()){
    elapsed+=row.gapMs
    if(!row.check.checked)continue
    const {step,source}=row.variants[row.choice.value]
    result.push({index:i+1,step,source,variants:row.variants.filter(Boolean),gapMs:result.length?elapsed:0})
    elapsed=0
  }
  return result
}

// Construct a fresh, minimal payload. Never serialize the draft, alternative
// arguments, suggestion descriptions or the original images by default.
function contextFor(events,offers,timing,includeDetails,includeControls){
  const aliases=new Map()
  return {
    events:events.map(({index,step,source,gapMs,variants},i)=>{
      const args=step.args,window=args.window_id?.$window
      const event={index,action:step.rawName,source,gapMs:!i||timing==='ignore'?0:timing==='keep'?gapMs:timing}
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

export function organizer({list,rows,tools,names,uuid,submit,timeline,hint,insert,describeVariant}){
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
  let mode='raw',options,error,job,events=[],offers=[],timing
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
  tab('ai','AI 整理')
  if(rows.length)request('ai.organizers').then(data=>{
    if(!dialog.open)return
    options=data
    for(const p of data.plugins)tab(p.id,p.title+' · '+p.plugin)
    if(mode==='ai')refresh()
  },e=>{error=detail(e);if(dialog.open&&mode==='ai')refresh()})

  function cancel(){
    if(job)request('ai.cancelOrganize',{id:job}).catch(()=>{})
    job=null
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
    const local=mode==='local',ai=mode==='ai'
    external.hidden=local
    stop.hidden=!job
    send.hidden=!!job
    const valid=events.length&&timing!==null
    offers=valid?candidates(events,tools,names,timing):[]
    status.textContent=message||(!valid?'请先勾选动作并核对间隔。':'')
    if(local){
      if(valid)show(offers.map(c=>({id:c.id})))
      return
    }
    const plugin=options?.plugins.find(p=>p.id===mode)
    destination.textContent=ai?(options?.model?options.model+' · '+options.base:
      error||(options?'请先在设置中选择模型。':'正在读取模型设置…')):'整理插件 · '+plugin.title+'（'+plugin.plugin+'）'
    controls.label.hidden=!events.some(e=>e.variants.some(v=>v.source==='control'||v.source==='text'))
    images.label.hidden=!ai||!events.some(e=>rows[e.index-1].frame)
    send.disabled=!valid||!(ai?options?.model:plugin)
    if(valid&&plugin){
      const context=contextFor(events,offers,timing,details.input.checked,controls.input.checked)
      const issue=argumentSizeIssue(plugin,{context})
      if(issue){
        send.disabled=true
        status.textContent=issue+'。请减少勾选项或关闭详情，也可以切换到本地整理。'
      }
    }
    send.textContent=ai?'发送并整理':'交给插件整理'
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
    const id=job=uuid()
    refresh('正在整理…')
    const {base,model}=options
    const context=contextFor(events,offers,timing,details.input.checked,controls.input.checked)
    const frames=mode==='ai'&&images.input.checked?
      events.map(({index})=>({index,image:rows[index-1].frame})).filter(f=>f.image):[]
    try{
      const data=await request('ai.organize',{id,base,model,provider:mode,context,frames})
      if(job===id)show(data.suggestions,data.summary)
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
      refresh()
    },
    dispose:cancel,
    commit(apply=insert){
      if(submit.disabled)return
      try{
        const nodes=materialize(events,[...accepted],tools,uuid,timing)
        if(accepted.size){
          const invalid=validate(nodes,new Map())
          if(invalid)throw Error(invalid.msg)
        }
        apply(nodes,accepted.size?materialize(events,[],tools,uuid,timing):null)
      }catch(e){
        dialog.querySelector('.mt-error').textContent=e.message
      }
    }
  }
}
