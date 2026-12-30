import {h,icon} from '../../sdk/core.js'

export const caughtError={name:'错误',schema:{properties:{message:{},nodeId:{},timeout:{},attempts:{},effect:{}}}}

const defaults={retries:0,delayMs:500,timeoutMs:0,ignore:false,requireMatch:false}
const numbers=[
  ['retries','retries','重试次数',100],
  ['delayMs','delay','重试间隔 (ms)',86400000],
  ['timeoutMs','timeout','单次超时 (ms)',86400000],
]
const valid=(value,max)=>Number.isInteger(value)&&value>=0&&value<=max

export function failureIssue(policy,canMatch){
  if(policy===undefined)return ''
  if(!policy||typeof policy!=='object'||Array.isArray(policy))return '请检查失败处理设置'
  for(const [key,,label,max] of numbers){
    if(policy.drafts?.[key]!==undefined||policy[key]!==undefined&&!valid(policy[key],max)){
      return label+' 需为 0 到 '+max+' 的整数'
    }
  }
  if(Object.keys(policy.drafts??{}).length)return '请检查未完成的失败处理设置'
  if(['ignore','continueOnUnknown','requireMatch'].some(key=>policy[key]!==undefined&&typeof policy[key]!=='boolean'))return '请检查失败处理选项'
  if(policy.requireMatch&&!canMatch)return '该工具不支持匹配条件，请取消「未命中算失败」'
  return ''
}

export function failureSummary(policy){
  if(!policy)return ''
  return [policy.requireMatch&&'未命中算失败',policy.timeoutMs>0&&'超时 '+policy.timeoutMs+' ms',
    policy.retries>0&&'重试 '+policy.retries+' 次',policy.ignore&&'忽略普通失败',
    policy.continueOnUnknown&&'结果未知时继续'].filter(Boolean).join(' · ')
}

export function failureEditor(n,canMatch,edit,evidenceAware){
  const policy={...defaults,...n.failure}
  const status=h('span'),summary=h('summary','',icon('down'),'失败处理',status)
  summary.dataset.role='macro-failure'
  const grid=h('div','mc-failure-numbers'),options=h('div','mc-failure-options')
  const hint=h('div','mc-failure-hint','重试次数不含首次执行。超时填 0 沿用原限制，等待授权不计时。拒绝授权或停止后不会重试。')
  const warning=h('div','mc-failure-risk',evidenceAware?
    '写操作仅在确认未派发时自动重试。提供方报告已生效或实际效果未知时，请核对原目标。选择继续不会重试，也不会生成本步输出。':
    '当前宏服务未声明支持独立处理未知结果。请先升级宏服务并核对写操作的重试与忽略设置。')
  const error=h('div','mc-warning')
  const panel=h('details','mc-flow-options mc-failure',summary,grid,options,hint,warning,error)
  function refresh(){
    status.textContent=failureSummary(policy)
    error.textContent=failureIssue(n.failure,canMatch)
    warning.hidden=evidenceAware&&!(policy.retries>0||policy.continueOnUnknown||policy.ignore)
  }
  function update(){
    if(policy.drafts||policy.continueOnUnknown||Object.keys(defaults).some(key=>policy[key]!==defaults[key]))n.failure=policy
    else delete n.failure
    refresh()
    edit()
  }
  for(const [key,role,label,max] of numbers){
    const input=h('input')
    input.dataset.role='failure-'+role
    input.inputMode='numeric'
    input.placeholder=String(defaults[key])
    input.value=policy.drafts?.[key]??policy[key]
    input.ariaInvalid=String(policy.drafts?.[key]!==undefined||!valid(policy[key],max))
    input.oninput=()=>{
      const text=input.value.trim()
      const value=text?Number(text):defaults[key]
      const ok=/^\d*$/.test(text)&&valid(value,max)
      input.ariaInvalid=String(!ok)
      if(ok){
        policy[key]=value
        if(policy.drafts){
          delete policy.drafts[key]
          if(!Object.keys(policy.drafts).length)delete policy.drafts
        }
      }else policy.drafts={...policy.drafts,[key]:input.value}
      update()
    }
    grid.append(h('label','',label,h('span','mf-control',input)))
  }
  function option(key,role,label){
    const check=h('input')
    check.type='checkbox'
    check.dataset.role='failure-'+role
    check.checked=policy[key]===true
    check.disabled=key==='continueOnUnknown'&&!evidenceAware
    check.onchange=()=>{
      policy[key]=check.checked
      if(key==='continueOnUnknown'&&!check.checked)delete policy[key]
      if(key==='requireMatch'&&!canMatch)check.disabled=true
      update()
    }
    options.append(h('label','',check,label))
  }
  if(canMatch||policy.requireMatch)option('requireMatch','match','未命中算失败')
  option('ignore','ignore',evidenceAware?'忽略普通失败，结果设为 null':'忽略最终失败并继续，结果设为 null')
  option('continueOnUnknown','unknown','结果未知时继续，不生成输出')
  refresh()
  panel.open=!!error.textContent
  return panel
}
