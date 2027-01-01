import {h} from '../../sdk/platform/dom.js'
import {request,runtimeEvents} from './ui-platform.js'
import {find,detail} from './ui-controls.js'
import {policyPanel,pendingPolicies} from './ui-tools.js'
import {titles,help} from './ui-source-policy.js'

function button(name,label,fn){
  const b=h('button','',label)
  b.dataset.role=name
  b.onclick=fn
  return b
}

function consentGroups(entries,revoke){
  const groups=new Map()
  for(const entry of entries){
    const {id,caller,callerStamp,provider,providerStamp,service,version,method,plugin,stamp,server,rawName,
      definition,inputs,deliver,digest}=entry
    const key=JSON.stringify([caller,callerStamp,provider,providerStamp,service,version,method])
    if(!groups.has(key))groups.set(key,h('section','consent-group',
      h('strong','','调用方 ',h('bdi','',caller)),
      h('p','','交互委托 · 服务提供方 ',h('bdi','',provider+' / '+service+'.'+method+' v'+version))))
    const target=[plugin,server,rawName].join(' / ')
    const remove=button('consent-revoke','撤回',()=>revoke(id))
    remove.ariaLabel='撤回 '+caller+' 调用 '+target+' 的授权 · '+digest.slice(0,12)
    const details=[
      ['调用方修订',callerStamp],['服务提供方修订',providerStamp],['工具包修订',stamp],
      ['工具定义',definition],['参数摘要',digest]
    ]
    const row=h('div','consent-entry',
      h('div','access-control',h('bdi','',target),remove),
      h('p','','输入字段 ',h('bdi','',inputs.join('、')||'无'),' · 仅交付 ',h('bdi','',deliver.join('、')||'无')),
      h('details','',h('summary','','修订与参数摘要 · '+digest.slice(0,12)),
        h('dl','',...details.flatMap(([label,value])=>[h('dt','',label),h('dd','',h('bdi','',value))]))))
    Object.assign(row.dataset,{consentId:id,caller,service,method})
    groups.get(key).append(row)
  }
  return [...groups.values()]
}

export function security(panel){
  return function open(focus,policy){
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
    let selected=policy?'global':panel?'library':'plugins',busy=false,serial=0
    d.append(h('div','dialog-title',h('h2','','安全与权限'),button('security-done','完成',()=>d.close())),
      tabs,hint,search,status,body)
    const fail=e=>{status.textContent=e.detail||(!e.code&&e.message)||detail(e)}
    async function save(apply){
      if(busy)return
      busy=true
      status.textContent=''
      body.inert=true
      try{
        await apply()
        if(d.open)await render()
      }catch(e){
        if(selected==='consents'&&e.code==='writeUnknown')status.textContent='未能确认撤回结果，请重新打开「能力授权」核对。'
        else fail(e)
      }
      finally{body.inert=false;busy=false}
    }
    const change=(row,op,revision)=>save(()=>panel.apply(row,op,revision,()=>d.open))
    const revoke=id=>save(()=>request('tools.revokeConsent',{id}))
    async function render(){
      const n=++serial
      status.textContent=''
      for(const b of tabs.children)b.ariaPressed=String(b.dataset.tab===selected)
      if(selected==='consents'){
        hint.textContent='这里列出已为当前安装修订记住的工具委托。仅限相同参数，不包含自动化、录制或外发授权。实际调用仍须核对当前策略。'
        body.replaceChildren(h('p','','正在读取授权…'))
        try{
          const entries=await request('tools.consents')
          if(!d.open||n!==serial)return
          body.replaceChildren(...consentGroups(entries,revoke))
          if(!entries.length)body.append(h('p','','当前没有已记住的工具委托。'))
          filter()
        }catch(e){
          if(!d.open||n!==serial)return
          body.replaceChildren()
          fail(e)
        }
        return
      }
      if(selected!=='library'){
        hint.textContent=selected==='plugins'?'插件按目录和版本信任。停用后无法调用其工具，来源变化需重新核对。':help[selected]
        body.replaceChildren(...policyPanel(selected))
        filter()
        if(policy){
          const target=[...body.querySelectorAll('select')].find(el=>policy.plugin?
            el.dataset.plugin===policy.plugin:policy.tool&&el.dataset.tool===policy.tool)
          target?.scrollIntoView({block:'center'})
          target?.focus()
          policy=null
        }
        return
      }
      hint.textContent=panel.hint
      const rows=await panel.rows({current:()=>d.open&&n===serial,button,change})
      if(!d.open||n!==serial)return
      body.replaceChildren(...rows)
      if(!rows.length)body.append(h('p','',panel.empty))
      filter()
      if(focus){
        rows.find(el=>el.dataset.itemId===focus)?.scrollIntoView({block:'center'})
        focus=null
      }
    }
    const refresh=()=>{
      if(busy)return
      const choices={...panel&&{library:panel.title},plugins:'插件信任',consents:'能力授权',...titles,global:'全局禁止'}
      if(pendingPolicies.length)choices.legacy='旧授权 · '+pendingPolicies.length
      if(!Object.hasOwn(choices,selected))selected='plugins'
      tabs.replaceChildren()
      for(const [key,label] of Object.entries(choices)){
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
      render().catch(fail)
    }
    runtimeEvents.addEventListener('catalog',refresh)
    d.onclose=()=>{runtimeEvents.removeEventListener('catalog',refresh);d.remove()}
    document.body.append(d)
    d.showModal()
    refresh()
  }
}
