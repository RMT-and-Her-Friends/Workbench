import {h} from './dom.js'
import {request,runtimeEvents} from './protocol.js'
import {find,detail,reviewAction} from './ai/controls.js'
import {policyPanel} from './ai/tools.js'
import {sources,help} from './ai/source-policy.js'

function preview(review){return review.summary.join('\n').replace(/[\u202a-\u202e\u2066-\u2069]/g,c=>'\\u'+c.charCodeAt(0).toString(16))}

// A ticket is never serialized into a macro or a draft. Closing any review
// drops it without changing a setting or dispatching an action.
export async function acceptScope(review,op){
  const auto=op==='automatic'||op==='save'
  const run=op==='run'
  const title=auto?'核对自动执行范围':run?'首次运行或范围有变化':'核对宏执行范围'
  const text=auto?'授权此宏手动运行，并允许下列规则在后台运行。包含所列子宏、监测和动态参数。':
    '仅信任此宏及下列依赖的执行范围。不会授权其他宏、AI 对话或插件视图。'
  const result=await reviewAction(title,text,[['trust-scope',run?'信任并运行':op==='save'?'授权并保存':'授权此范围','primary']],
    preview(review))
  if(result==='trust-scope')return true
  request('macro.dismissReview',{ticket:review.ticket}).catch(()=>{})
  return false
}

function button(name,label,fn){
  const b=h('button','',label)
  b.dataset.role=name
  b.onclick=fn
  return b
}

export function security(state,monitor){
  return function open(focus){
    find('#tool-menu:popover-open')?.hidePopover()
    const d=h('dialog','security')
    d.ariaLabel='安全与权限'
    const tabs=h('nav'), body=h('div','access-list'), hint=h('p'), status=h('p','access-error')
    status.role='status'
    const search=h('input')
    search.placeholder='按名称筛选'
    search.ariaLabel=search.placeholder
    search.type='search'
    const filter=()=>{
      const q=search.value.trim().toLowerCase()
      for(const row of body.children)row.hidden=!row.textContent.toLowerCase().includes(q)
    }
    search.oninput=filter
    let selected='library',busy=false,serial=0
    d.append(h('div','dialog-title',h('h2','','安全与权限'),button('security-done','完成',()=>d.close())),
      tabs,hint,search,status,body)
    const fail=e=>{status.textContent=e.detail||(!e.code&&e.message)||detail(e)}
    async function change(row,op,revision){
      if(busy)return
      busy=true
      status.textContent=''
      body.inert=true
      try{
        const params={macroId:row.id,revision,op}
        if(op==='inspect'){
          const review=await request('macro.permission',params)
          if(d.open)await reviewAction('当前执行范围','包含此宏及相应依赖，关闭窗口不会修改授权。',[],preview(review))
          return
        }
        if(op==='manual'||op==='automatic'){
          const review=await request('macro.permission',params)
          if(!d.open||!await acceptScope(review,op))return
          params.ticket=review.ticket
        }
        const data=await request('macro.permission',params)
        monitor(data.triggers)
        await render()
      }catch(e){fail(e)}
      finally{body.inert=false;busy=false}
    }
    async function render(){
      const n=++serial
      status.textContent=''
      for(const b of tabs.children)b.ariaPressed=String(b.dataset.tab===selected)
      if(selected!=='library'){
        hint.textContent=selected==='plugins'?'插件按目录和版本信任。停用后无法调用其工具，来源变化需重新核对。':help[selected]
        body.replaceChildren(...policyPanel(selected))
        filter()
        return
      }
      hint.textContent='自建宏直接运行。撤销会停止相关运行和自动化，下次可以重新核对。禁止还会阻止其他宏调用它。'
      if(!await state.persist())throw new Error(state.error)
      const revision=state.revision
      const data=await request('macro.permissions',{revision})
      if(!d.open||n!==serial)return
      monitor(data.triggers)
      const rows=data.rows.map(row=>{
        const action=(op,label)=>button('permission-'+op,label,()=>change(row,op,revision))
        const line=h('div','access-buttons')
        if(row.blocked)line.append(action('unblock','解除禁止'))
        else{
          line.append(row.manual?action('inspect','查看范围'):action('manual','重新授权'))
          if(row.enabled)line.append(row.automatic?action('stopAuto','撤销自动触发'):action('automatic','授权自动触发'))
          if(row.manual||row.automatic)line.append(action('revoke','撤销'))
          line.append(action('deny','禁止'))
        }
        const label=row.blocked?'已禁止':(row.manual?'允许执行':'运行前核对')+(row.interactive?' · 部分工具逐次询问':'')+
          (row.enabled?(row.automatic?' · 自动触发已授权':' · 自动触发已暂停'):'')
        const el=h('section','',h('strong','',h('bdi','',row.name)),h('small','',row.source+' · '+label),
          row.problem&&!row.blocked?h('p','access-error',row.problem):null,line)
        el.dataset.macroId=row.id
        return el
      })
      body.replaceChildren(...rows)
      if(!rows.length)body.append(h('p','','还没有宏。新建或导入后可在这里管理。'))
      filter()
      if(focus){
        rows.find(el=>el.dataset.macroId===focus)?.scrollIntoView({block:'center'})
        focus=null
      }
    }
    for(const [key,label] of Object.entries({library:'宏与自动化',plugins:'插件信任',...sources,chat:'AI 工具',macro:'宏工具',global:'全局禁止'})){
      const b=button('security-'+key,label,()=>{
        if(busy)return
        selected=key
        search.value=''
        body.replaceChildren()
        render().catch(fail)
      })
      b.dataset.tab=key
      tabs.append(b)
    }
    const refresh=()=>{if(!busy)render().catch(fail)}
    runtimeEvents.addEventListener('catalog',refresh)
    d.onclose=()=>{runtimeEvents.removeEventListener('catalog',refresh);d.remove()}
    document.body.append(d)
    d.showModal()
    refresh()
  }
}
