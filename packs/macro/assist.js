import {h} from '../../sdk/core.js'
import {request} from './bridge.js'
import {detail} from '../../sdk/workspace.js'
import {button,dialog,stepTitle,contributions,replacementIssue} from './steps.js'
import {automaticCaller,planReview,reviewContext} from './assist-plan.js'

const label={draft:'生成草稿',edit:'修改选区',inspect:'变量与调用',diagnose:'分析失败'}
const hint={draft:'例如，生成一个 1 到 6 的随机整数，再返回结果。',edit:'例如，把选中动作的等待时长改为 500 毫秒。',inspect:'可选，如哪些变量没有写入，哪些调用可能失效？',diagnose:'可选，补充预期结果或操作环境。'}
const format=v=>JSON.stringify(v,null,2)
function relations({variables,calls,callers}){
  const list=h('div','mx-links')
  const kinds={read:'读',write:'写',delete:'删除'}
  for(const v of variables){
    const uses=v.uses.map(u=>u.order+' '+u.kinds.map(k=>kinds[k]||k).join('/')+(u.disabled?'（停用）':''))
    list.append(h('p','',h('bdi','',v.path),v.ambiguous?' · 可能与动作结果重名':'','　'+uses.join('、')))
  }
  for(const c of calls)list.append(h('p',c.target===null?'mx-error':'',c.order+' → '+(c.target??'缺少目标宏')+(c.disabled?'（停用）':'')))
  for(const c of callers)list.append(h('p','',c.name+' · '+c.order+' → 当前宏'+(c.disabled?'（停用）':'')))
  if(!list.childElementCount)list.append(h('p','','未发现命名变量或宏调用。'))
  return list
}

function diff({order,before,after,field}){
  const title=order+' · '+stepTitle(after)
  if(before)return h('div','mx-diff',h('strong','',title),
    h('pre','mx-minus','修改前\n'+format(before[field])),h('pre','mx-plus','修改后\n'+format(after[field])))
  const {id,definition,title:_,branches,then,else:other,...visible}=after
  return h('div','mx-diff',h('strong','','新增 '+title),h('pre','mx-plus',format(visible)))
}

export function assist({item,items,selected,targets,uuid,failure,current,commit}){
  const mode=h('select'),input=h('textarea'),details=h('input')
  for(const [key,name] of Object.entries(label)){
    const option=new Option(key==='edit'?name+' · '+selected.size:name,key)
    option.disabled=key==='edit'&&!selected.size||key==='diagnose'&&!failure
    mode.add(option)
  }
  mode.value=selected.size?'edit':failure?'diagnose':'draft'
  mode.ariaLabel='辅助方式'
  mode.dataset.role='assist-mode'
  input.dataset.role='assist-text'
  input.maxLength=4000
  input.ariaLabel='编辑要求或问题'
  input.rows=3
  details.type='checkbox'
  details.dataset.role='assist-details'
  const opt=h('label','',details,'附上步骤参数或变量赋值（可能包含私人信息）')
  const to=h('small'),intro=h('p'),local=h('div'),payload=h('pre')
  const peek=h('details','',h('summary','','查看将发送的内容'),payload)
  const status=h('p'),result=h('section','mx-result')
  status.role='status'
  status.dataset.role='assist-status'
  const send=button('assist-send','发送并预览',sendReview),cancel=button('assist-cancel','取消请求',()=>{stop();refresh('已取消请求。')})
  const apply=button('assist-apply','应用修改',accept)
  const d=dialog('宏辅助编辑 · '+item.name,h('div','mx-editor',
    h('div','mx-line',mode,to),intro,local,input,opt,peek,status,result,
    h('footer','',button('assist-close','关闭',()=>d.close()),cancel,send,apply)))
  let config,configError,job,review,plan
  const live=()=>d.open&&mode.isConnected
  function stop(){
    if(job)request('ai.cancelEditMacro',{id:job}).catch(()=>{})
    job=null
  }
  function busy(flag){
    input.disabled=mode.disabled=details.disabled=flag
    cancel.hidden=!flag
    send.hidden=flag
    send.classList.toggle('primary',!plan)
    apply.hidden=!plan
    apply.className='primary'
  }
  function message(text,error=false){
    status.className=error?'mx-error':''
    status.textContent=text
  }
  function refresh(note=''){
    plan=review=null
    busy(false)
    result.replaceChildren()
    local.replaceChildren()
    const task=mode.value
    opt.hidden=task==='draft'||task==='inspect'
    input.placeholder=hint[task]
    intro.textContent={
      draft:'预览新步骤，确认后追加到当前宏末尾。仅发送要求与可用动作目录。',
      edit:'仅可调整选中步骤的参数或赋值。默认发送动作类型、顺序和参数定义。',
      inspect:'下方引用在本机整理。发送后模型可看到步骤类型、变量名和相关宏名，不含变量当前值。',
      diagnose:'发送本次失败信息与步骤类型。错误中可能含路径和输入内容，请先检查。',
    }[task]
    if(task==='diagnose')local.append(h('pre','',failure))
    send.disabled=true
    apply.hidden=true
    message(note)
    try{
      review=reviewContext({mode:task,item,items,tools:contributions(),selected,instruction:input.value,
        details:!opt.hidden&&details.checked,failure})
      if(task==='inspect')local.append(relations(review.context.relations))
      if(review.context.steps.length>512||review.context.catalog.length>512){
        review=null
        payload.textContent=''
        return message('一次最多可发送 512 步及 512 个动作定义。请缩小范围。',true)
      }
      payload.textContent=format(review.context)
      send.disabled=!config?.model||(['edit','draft'].includes(task)&&!input.value.trim())
    }catch(error){payload.textContent='';message(error.message,true)}
  }
  function guard(){
    if(!current())throw new Error('宏或工具已变化，请重新打开辅助编辑。')
    const owner=automaticCaller(item,items)
    if(owner)throw new Error('如需应用，请先关闭「'+owner.name+'」的触发器，避免自动运行修改后的宏。')
  }
  async function sendReview(){
    if(!review||job||send.disabled)return
    if(!current())return message('宏或工具已变化，请重新打开辅助编辑。',true)
    const id=job=uuid()
    plan=null
    busy(true)
    result.replaceChildren()
    message('正在分析…')
    try{
      const {base,model}=config
      const answer=await request('ai.editMacro',{id,provider:'ai',base,model,context:review.context})
      if(!live()||job!==id)return
      if(!current())throw new Error('宏或工具已变化，请重新打开辅助编辑。')
      const proposal=planReview(review,answer,uuid,node=>replacementIssue(node,targets))
      message(answer.summary)
      if(proposal){
        result.append(...proposal.rows.map(diff))
        try{guard()}catch(e){result.append(h('p','mx-error',e.message));return}
        plan=proposal
        apply.textContent=(mode.value==='draft'?'追加草稿':'应用修改')+' · '+plan.rows.length+' 步'
      }
    }catch(error){if(live()&&job===id)message(error.detail||error.message||detail(error),true)}
    finally{if(live()&&job===id){job=null;busy(false)}}
  }
  function accept(){
    if(!plan||job||!live())return
    try{
      guard()
      commit(plan)
      d.close()
    }catch(error){message(error.message,true)}
  }
  // The same dialog is reused. A close event queued for a previous view
  // must not cancel a newly opened review.
  function dismiss(){
    if(live())return
    d.removeEventListener('close',dismiss)
    stop()
  }
  d.addEventListener('close',dismiss)
  mode.onchange=()=>{details.checked=false;input.value='';refresh();input.focus()}
  details.onchange=()=>refresh()
  input.oninput=()=>{
    if(plan||result.childElementCount||status.textContent)return refresh()
    if(!review)return
    review.context.instruction=input.value.trim()
    payload.textContent=format(review.context)
    send.disabled=!config?.model||(['draft','edit'].includes(mode.value)&&!input.value.trim())
  }
  to.textContent='正在读取模型设置…'
  refresh()
  input.focus()
  request('ai.macroEditor').then(data=>{config=data},e=>{configError=detail(e)}).then(()=>{
    if(!live())return
    to.textContent=config?.model?config.model+' · '+config.base:configError||'请先在设置中选择模型。本地引用检查仍可用。'
    refresh()
  })
}
