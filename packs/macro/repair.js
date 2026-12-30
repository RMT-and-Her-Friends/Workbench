import {h} from '../../sdk/core.js'
import {assistant,features} from './bridge.js'
import {samePreview} from './assistance-service.js'
import {confirmAction} from '../../sdk/workspace.js'
import {button} from './steps.js'
import {targetEditor,targetIssue,targetSummary} from './target.js'
import {argumentSizeIssue,controlOptions} from './fields.js'

// Only called for actions the host can convert without dropping behavior.
function initialTarget(node){
  if(node.kind==='target')return structuredClone(node)
  const {window_id,x,y,...selector}=node.args
  const windowTitle=window_id?.$window
  const scope=windowTitle?'window':node.rawName==='screen_mouse'?'desktop':'foreground'
  const locator=node.rawName==='invoke_control'?{type:'control',args:selector}:{type:'point',args:{x,y}}
  return {id:node.id,kind:'target',breakpoint:node.breakpoint,scope,windowTitle,locators:[locator]}
}

const errorText=e=>e?.detail||e?.message||'操作未完成，请重试。'
const buttons=(...nodes)=>h('div','mr-buttons',...nodes)
const action=(role,label,run)=>button('repair-'+role,label,run)
const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms))

export function repairPanel({data,path,node,tools,uuid,pickers,controls,decide}){
  const warning=data.effect==='applied'?'提供方报告操作已生效，重试可能造成重复操作。':
    data.effect==='unknown'?'无法确定操作是否已生效，重试可能造成重复操作。':''
  const feedback=h('div','mr-feedback'),content=h('div'),actions=buttons()
  const panel=h('section','mc-repair',path?h('strong','',path):null,h('div','mr-fault',data.message),
    h('small','',warning||'仅重试当前步骤。如果动作已部分生效，请先核对结果。'),actions,content,feedback)
  panel.dataset.role='macro-repair'
  feedback.role='status'
  let review,disposed=false,busy=false,draft,mode
  const original=node&&data.canReplace&&initialTarget(node)
  const foreground=original?.scope==='foreground'||node?.plugin==='rmt-input'&&
    !node.args.window_id&&node.rawName!=='screen_mouse'&&node.args.mode!=='background'
  async function submit(choice,target,confirmed=false){
    if(disposed||busy)return
    if(target){
      const issue=targetIssue(target,tools)
      if(issue){feedback.textContent=issue;return}
    }
    if(choice==='retry'&&warning&&!confirmed){
      confirmAction({title:'是否再次执行当前步骤？',description:warning+'请先核对结果。',
        label:'已核对，重试',action:'repair-confirm',accept:()=>submit(choice,target,true)})
      return
    }
    busy=true
    actions.inert=content.inert=true
    review?.cancel()
    try{
      if(choice==='retry'&&(target?target.scope==='foreground':foreground)){
        feedback.textContent='请切到目标窗口，2.5 秒后重试。按 Esc 可停止。'
        await delay(2500)
        if(disposed||!panel.isConnected)return
      }
      await decide(choice,target&&structuredClone(target))
    }catch(e){feedback.textContent=errorText(e)}
    finally{busy=false;actions.inert=content.inert=false}
  }
  const retry=action('retry','重试',()=>submit('retry'))
  const manual=action('edit','重新定位',()=>open('edit'))
  const assist=action('assist','辅助修复',()=>open('assist'))
  const end=action('fail','结束',()=>submit('fail'))
  actions.append(retry)
  if(original)actions.append(manual,assist)
  actions.append(end)
  function open(next){
    review?.cancel()
    review=null
    mode=mode===next?null:next
    manual.ariaExpanded=String(mode==='edit')
    assist.ariaExpanded=String(mode==='assist')
    retry.textContent=mode?'按原设置重试':'重试'
    feedback.textContent=''
    content.replaceChildren()
    if(mode==='assist'){
      const source=draft||original
      review=analysis({original:source,message:data.message,runId:data.id,failureTicket:data.ticket,controls,uuid,accept(locator){
        draft=structuredClone(source)
        draft.locators[0]=locator
        open('edit')
      }})
      content.append(review.root)
    }
    if(mode==='edit'){
      draft??=structuredClone(original)
      const apply=action('apply','应用并重试',()=>submit('retry',draft))
      apply.className='primary'
      const reset=action('reset','还原',()=>{draft=null;mode=null;open('edit')})
      const editor=targetEditor(draft,tools,()=>{feedback.textContent=''},pickers)
      content.append(editor,buttons(apply,reset),h('small','',node.kind==='target'
        ?'应用后保存此步骤，可从宏的「…」菜单撤销。'
        :'应用后将此步骤保存为「定位点击」，可从宏的「…」菜单撤销。'))
    }
    panel.scrollIntoView({block:'nearest'})
  }
  return {panel,dispose(){
    disposed=true
    review?.cancel()
    panel.remove()
    content.replaceChildren()
  }}
}

function analysis({original,message,runId,failureTicket,controls,uuid,accept}){
  const {scope,windowTitle}=original
  const methods=original.locators.map(l=>({
    type:l.type,label:targetSummary({scope,locators:[l]})
  }))
  const context={error:message,scope,methods,candidates:[]}
  const selectors=new Map()
  const form=h('div'),status=h('div','mr-feedback','正在读取可用服务…'),result=h('div')
  const root=h('div','mr-analysis',form,status,result)
  const provider=h('select'),info=h('small'),preview=h('pre'),scene=h('div')
  provider.dataset.role='repair-provider'
  provider.ariaLabel='分析服务'
  status.role='status'
  let service,config,image,pending,review,closed=false
  const chosen=()=>config?.plugins.find(p=>p.id===provider.value)
  const stop=action('cancel','取消',()=>{cancel();status.textContent='已取消。'})
  stop.hidden=true
  root.append(stop)
  function settle(){
    pending=null
    form.inert=result.inert=false
    stop.hidden=true
  }
  function cancel(){
    const id=pending||review?.id
    if(id)service.cancel(id).catch(()=>{})
    review=null
    settle()
  }
  async function run(message,work,done){
    if(pending||closed)return
    cancel()
    const id=pending=uuid()
    form.inert=true
    stop.hidden=false
    status.textContent=message
    result.replaceChildren()
    try{
      const value=await work(id)
      if(pending!==id)return
      status.textContent=''
      done(value,id)
    }catch(e){if(pending===id)status.textContent=errorText(e)}
    finally{if(pending===id)settle()}
  }
  function update(){
    if(review)cancel()
    preview.textContent=JSON.stringify(context,null,2)
    const plugin=chosen()
    const issue=argumentSizeIssue(plugin,{context})
    info.textContent=plugin?issue||plugin.destination||'所选插件只接收下方的文字信息。':config?.unavailable||'暂无可用辅助服务，可手动重新定位。'
    send.disabled=!plugin||!!issue
    clear.hidden=!issue||!context.candidates.length
    result.replaceChildren()
    status.textContent=''
    scene.replaceChildren()
    if(image){
      const img=h('img')
      img.src=image
      img.alt='即将发送的截图'
      scene.append(img,action('remove','移除截图',()=>{image=null;update()}))
    }
  }
  const read=action('controls','读取控件',()=>run('正在读取可调用控件…',()=>controls(windowTitle),list=>{
    if(!list)return
    selectors.clear()
    context.candidates=[]
    for(const {selector:s,disabled} of controlOptions(list,'invoke_control')){
      if(disabled)continue
      const id='C'+(selectors.size+1)
      const title=[s.parent_name,s.parent_id,s.control_type,s.name,s.automation_id].filter(Boolean).join(' · ')
      context.candidates.push({id,title})
      selectors.set(id,s)
    }
    update()
    status.textContent='已读取 '+selectors.size+' 个可调用控件。'
  }))
  read.hidden=scope!=='window'
  const clear=action('clear-controls','移除候选控件',()=>{
    selectors.clear()
    context.candidates=[]
    update()
  })
  const capture=action('capture',scope==='desktop'?'截取整个桌面':'截取窗口画面',()=>{
    const wait=scope!=='window'
    run(wait?'请切到目标画面，3 秒后截图…':'正在截图…',async id=>{
      if(wait)await delay(3000)
      if(id!==pending||!root.isConnected)return
      return service.capture({id,runId,failureTicket,scope,windowTitle})
    },url=>{image=url;update()})
  })
  const send=action('send','发送并分析',()=>run('正在分析…',id=>service.execute({
    id,runId,failureTicket,provider:provider.value,context,
    selectors:Object.fromEntries(selectors),
    image:chosen()?.images?image:undefined
  }),({summary,suggestions,adopt},id)=>{
    result.append(h('div','mr-feedback',summary))
    if(!suggestions.length||!adopt){
      result.append(h('small','','没有可用的建议，可以手动重新定位。'))
      return
    }
    review={id,adopt}
    for(const [index,s] of suggestions.entries()){
      const label=s.id?context.candidates.find(c=>c.id===s.id)?.title:'查找文字 · '+s.text
      if(!label)continue
      result.append(h('div','mr-suggestion',action('accept','采用',async()=>{
        if(closed||pending||review?.id!==id)return
        pending=id
        form.inert=result.inert=true
        stop.hidden=false
        try{
          const {locator}=await review.adopt([index+1])
          if(closed||pending!==id)return
          const expected=s.id?selectors.get(s.id):{text:s.text}
          if(!expected||locator?.type!==(s.id?'control':'text')||!samePreview(locator.args,expected))
            throw Error('实际定位与建议不一致，请重新核对。')
          review=null
          settle()
          accept(locator)
        }catch(e){
          if(!closed&&pending===id){
            cancel()
            result.replaceChildren()
            status.textContent=errorText(e)
          }
        }
      }),h('div','',label,h('div','',h('small','',s.reason)))))
    }
  }))
  function select(){
    const target=chosen()
    send.textContent=target?.destination?'发送并分析':'交给插件分析'
    capture.hidden=!target?.images||!service.capture||!features.capture
    image=null
    update()
  }
  assistant('repair').then(api=>{
    if(closed)return
    service=api
    const options=config=api.settings
    for(const p of options.plugins)provider.add(new Option(p.title+' · '+p.plugin,p.id))
    provider.onchange=select
    if(options.plugins.length)form.append(h('div','mf-control',provider))
    form.append(info,h('details','',h('summary','','查看将发送的错误、定位描述和可选控件'),preview),
      scene,buttons(read,clear,capture,send))
    select()
  }).catch(e=>{if(!closed)status.textContent=errorText(e)+' 可手动重新定位。'})
  return {root,cancel(){closed=true;cancel();image=null;scene.replaceChildren()}}
}
