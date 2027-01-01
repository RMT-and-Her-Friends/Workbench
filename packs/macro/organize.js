import {h} from '../../sdk/core.js'
import {windowLabel} from './window.js'
import {argumentSizeIssue} from './fields.js'
import {assistant} from './bridge.js'
import {detail} from '../../sdk/workspace.js'
import {button,validate} from './steps.js'
import {candidates,gap,materialize,proposalSteps,selected,recordingChoices} from './organize-rules.js'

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

// Keep full event data on this page. Expand only the requested range and
// use the insertion rules for waits, control choices and nested actions.
function comparison(c,events,rows,tools,timing){
  const diff=h('details','mr-comparison',h('summary','','对照事件和步骤参数'))
  diff.dataset.role='organize-diff'
  function action(step){
    const {kind,title,rawName,args,branches,probe,failure}=step
    const label=kind==='variable'?'设置变量':kind==='if'?'条件判断':(title?title+' · ':'')+rawName
    const data=args??(kind==='variable'?{scope:step.scope,name:step.name,value:step.value}:
      {left:step.left,op:step.op,right:step.right})
    const line=h('li','',h('bdi','',label),h('code','',JSON.stringify(data)))
    if(failure)line.append(h('code','','失败处理 '+JSON.stringify(failure)))
    if(step.itemAs)line.append(h('div','','轮次变量 · '+step.itemAs))
    if(probe)line.append('检测',h('ol','',action(probe)))
    for(const children of [branches?.body,step.then]){
      if(children?.length)line.append(h('ol','',...children.map(action)))
    }
    return line
  }
  diff.ontoggle=()=>{
    if(!diff.open||diff.childElementCount>1)return
    const before=h('ol'),after=h('ol')
    before.dataset.role='organize-before'
    after.dataset.role='organize-after'
    before.start=c.start
    for(const entry of events){
      if(entry.index<c.start||entry.index>c.end)continue
      const row=rows[entry.index-1],line=action(entry.step)
      line.prepend(h('div','','原始间隔 '+row.gapMs+' ms · 当前 '+(entry===events[0]?0:gap(entry,timing))+' ms'))
      if(row.event)line.append(h('code','mr-before','原始事件 '+JSON.stringify(row.event)))
      before.append(line)
    }
    diff.append(h('b','','录制事件与当前转换'),before,h('b','','采纳后'))
    try{
      for(const node of proposalSteps(events,c,tools,timing))after.append(action(node))
      diff.append(after)
    }catch(error){diff.append(h('p','mr-note',error.message))}
  }
  return diff
}

export function organizer({list,rows,tools,names,steps,uuid,submit,timeline,hint,insert,describeVariant,current}){
  const dialog=list.closest('dialog'),modes=h('div','mr-modes'),panel=h('section','mr-review')
  const layout=h('div','mr-layout'),result=h('div','mr-result'),status=h('p','mr-review-status')
  status.role='status'
  list.before(modes,layout)
  layout.append(list,panel)
  modes.hidden=!rows.length
  const controls=option('controls','包含控件标识')
  const details=option('details','包含完整动作参数（含窗口标题和输入内容）')
  const images=option('frames','包含关键帧')
  const destination=h('p'),scope=h('p'),send=button('organize-send','发送并整理',run)
  const stop=button('organize-cancel','取消整理',()=>{cancel();refresh('已取消整理。')})
  const external=h('div','mr-external',destination,
    h('p','','默认仅发送勾选项的动作类型、来源、间隔、窗口代号和候选列表。'),
    controls.label,details.label,images.label,scope,h('div','mr-send',send,stop))
  panel.append(external,status,result)
  let mode='raw',service,options,job,preview,events=[],offers=[],timing
  const accepted=new Set(),rejected=new Set()
  let revision=0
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
    revision++
    const id=job||preview?.id
    if(id)service.cancel(id).catch(()=>{})
    job=preview=null
    panel.inert=false
  }
  function footer(){
    submit.disabled=!events.length||timing===null||!!job
    if(timeline)timeline.disabled=submit.disabled
    hint.textContent=accepted.size||rejected.size?
      '已采纳 '+accepted.size+' 条 · 已拒绝 '+rejected.size+' 条 · 插入后不运行':'仅插入勾选的原始动作，不会立即运行'
    submit.textContent=accepted.size?'插入整理结果':'插入到末尾'
  }
  function refresh(message){
    accepted.clear()
    rejected.clear()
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
      if(valid)show(offers.map(c=>({id:c.id})),null,message)
      return
    }
    const plugin=options?.plugins.find(p=>p.id===mode)
    destination.textContent=plugin?.destination||'整理插件 · '+plugin.title+'（'+plugin.plugin+'）'
    controls.label.hidden=!events.some(e=>e.variants.some(v=>v.source==='control'||v.source==='text'))
    images.label.hidden=!plugin?.images||!events.some(e=>rows[e.index-1].frame)
    send.disabled=!valid||!plugin
    scope.textContent=''
    if(valid&&plugin){
      const context=contextFor(events,offers,timing,details.input.checked,controls.input.checked)
      const count=key=>context.events.filter(event=>Object.hasOwn(event,key)).length
      const frames=images.input.checked&&!images.label.hidden?events.filter(e=>rows[e.index-1].frame).length:0
      scope.textContent='本次范围 · '+events.length+' 条事件，'+offers.length+' 个候选，'+count('control')+
        ' 条控件信息，'+count('detail')+' 条完整参数，'+frames+' 张关键帧'
      const issue=argumentSizeIssue(plugin,{context})
      if(issue){
        send.disabled=true
        status.textContent=issue+'。请减少勾选项或关闭详情，也可以切换到本地整理。'
      }
    }
    send.textContent=plugin?.destination?'核对外发并整理':'交给插件整理'
  }
  function show(suggestions,summary,message){
    status.textContent=(message?message+'\n':'')+(summary?'操作意图 · '+summary+'\n':'')+
      (!suggestions.length?'没有合适的建议，保留原始动作。':'共 '+suggestions.length+' 条建议。修改录制选项会重置建议。')
    const available=new Map(offers.map(c=>[c.id,c]))
    const cards=[]
    function paint(){
      for(const {c,card,toggle,reject} of cards){
        const on=accepted.has(c),off=rejected.has(c)
        const conflict=!on&&[...accepted].some(a=>a.start<=c.end&&a.end>=c.start)
        toggle.disabled=conflict||off
        toggle.textContent=on?'撤销采纳':conflict?'已重叠':'采纳'
        toggle.title=conflict?'请先撤销同一段的其他建议':''
        reject.disabled=on
        reject.textContent=off?'撤销拒绝':'拒绝'
        card.classList.toggle('adopted',on)
        card.classList.toggle('rejected',off)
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
        if(!current())return
        revision++
        if(accepted.has(c))accepted.delete(c)
        else accepted.add(c)
        paint()
      })
      const reject=button('organize-reject','拒绝',()=>{
        revision++
        if(rejected.has(c))rejected.delete(c)
        else rejected.add(c)
        paint()
      })
      const before=rows[c.start-1]
      const original=describeVariant(before.variants[before.choice.value])
      const card=h('article','mr-proposal',h('header','',locate,h('strong','',c.title),reject,toggle),
        h('p','mr-before',original,c.start===c.end?'':' 等 '+(c.end-c.start+1)+' 条'),
        h('p','mr-after','→ '+c.after),h('p','',reason||c.reason),comparison(c,events,rows,tools,timing))
      card.dataset.kind=c.kind
      cards.push({card,c,toggle,reject})
      result.append(card)
    }
    paint()
  }
  async function run(){
    if(job||send.disabled||!current())return
    cancel()
    const id=job=uuid()
    refresh('正在整理…')
    const context=contextFor(events,offers,timing,details.input.checked,controls.input.checked)
    const frames=!images.label.hidden&&images.input.checked?
      events.map(({index})=>({index,image:rows[index-1].frame})).filter(f=>f.image):[]
    try{
      const data=await service.execute({id,provider:mode,context,frames})
      if(job===id&&current()){
        if(data.adopt)preview={id,adopt:data.adopt}
        show(data.suggestions,data.summary)
      }else if(data.adopt)service.cancel(id).catch(()=>{})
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
      const changed=accepted.size||rejected.size||job||preview
      cancel()
      controls.input.checked=details.input.checked=images.input.checked=false
      timing=value
      events=selected(rows)
      for(const row of rows)if(!row.check.checked)row.interval.textContent=''
      for(const [i,event] of events.entries()){
        const label=rows[event.index-1].interval
        const text=i&&timing!==null?'+'+gap(event,timing)+' ms':''
        if(label.textContent!==text)label.textContent=text
      }
      refresh(changed?'录制选项已变化，已清除原选择，请重新核对。':'')
    },
    dispose:cancel,
    async commit(apply=insert){
      if(submit.disabled||!current())return
      const pending=preview,stamp=revision
      const valid=()=>dialog.open&&stamp===revision&&current()
      try{
        let choices=[...accepted]
        if(choices.length&&mode!=='local'){
          if(!pending)throw Error('建议已过期，请重新整理。')
          job=pending.id
          panel.inert=true
          footer()
          const ids=choices.map(c=>c.id)
          const resolved=await pending.adopt(ids)
          if(!valid()||job!==pending.id||pending!==preview)return
          choices=recordingChoices(events,choices,resolved)
        }
        const nodes=materialize(events,choices,tools,uuid,timing,steps)
        if(choices.length){
          const invalid=validate(nodes,new Map())
          if(invalid)throw Error(invalid.msg)
        }
        apply(nodes,choices.length?materialize(events,[],tools,uuid,timing):null,valid)
      }catch(e){
        if(dialog.open&&(!pending||preview===pending))dialog.querySelector('.mt-error').textContent=e.detail||e.message||detail(e)
      }finally{
        if(pending&&preview===pending&&job===pending.id){
          job=preview=null
          panel.inert=false
          if(dialog.open)refresh('如需更改选择，请重新整理。')
        }
      }
    }
  }
}
