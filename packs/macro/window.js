import {h} from '../../sdk/core.js'

// A plain string retains the original exact-title format. Object fields are
// conjunctive. No process paths, handles or temporary grant IDs are persisted.
export function windowIssue(value) {
  const fields=typeof value==='string'?{title:value}:value
  if(!fields||typeof fields!=='object'||Array.isArray(fields)||!Object.keys(fields).length)
    return '请填写完整标题或窗口条件'
  if(Object.hasOwn(fields,'title')&&Object.hasOwn(fields,'titleContains'))
    return '完整标题与标题片段不能同时使用'
  for(const [name,text] of Object.entries(fields)){
    if(!['title','titleContains','class','process'].includes(name))return '无法识别的窗口条件'
    if(typeof text!=='string'||!text||text.trim()!==text||text.length>512||/[\p{Cc}\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(text))
      return '请检查窗口条件的空白、不可见字符和长度（最多 512 个 UTF-16 单元）'
    if(name==='process'&&/[\\/:]/.test(text))return '请填写进程文件名，不含路径'
  }
  return ''
}

export function windowLabel(value) {
  if(typeof value==='string')return value
  return [value?.title,value?.titleContains&&'标题含「'+value.titleContains+'」',
    value?.process,value?.class&&'类 '+value.class].filter(Boolean).join(' · ')
}

export function windowSelector({title,process,class:cls}) {
  return {title,...(process&&{process}),...(cls&&{class:cls})}
}

// Keep the exact title for unique names unless the user requested all fields.
// Missing metadata cannot disambiguate a window from a more specific peer.
export function windowChoices(rows,precise=false) {
  const groups=new Map()
  for(const row of rows){
    if(!row.title?.trim())continue
    if(!groups.has(row.title))groups.set(row.title,[])
    groups.get(row.title).push(row)
  }
  const choices=[]
  for(const row of rows){
    const peers=groups.get(row.title)
    if(!peers)continue
    const binding=windowSelector(row)
    const selector=precise||peers.length>1?binding:row.title
    const ambiguous=peers.some(other=>other!==row&&
      (!binding.class||binding.class===other.class)&&
      (!binding.process||binding.process.toLowerCase()===other.process?.toLowerCase()))
    choices.push({row,selector,binding,ambiguous})
  }
  return choices
}

export function windowFields(value,change,{role='macro-window',pick,control=h('input'),pickRole=role+'-pick',pickLabel='选择'}={}) {
  const box=h('div','mf-window')
  const line=h('div','mf-control',control)
  const toggle=h('button','mf-pick','组合')
  toggle.type='button'
  toggle.title='设置标题片段、进程名和窗口类'
  toggle.dataset.role=role+'-advanced'
  const mode=h('select')
  mode.add(new Option('完整标题','title'))
  mode.add(new Option('标题包含','titleContains'))
  mode.dataset.role=role+'-mode'
  mode.ariaLabel='窗口标题匹配方式'
  const process=h('input'),cls=h('input')
  for(const [field,name,label] of [[process,'process','进程名，如 notepad.exe'],[cls,'class','窗口类，如 Notepad']]){
    field.dataset.role=role+'-'+name
    field.ariaLabel=field.placeholder=label
    field.autocomplete='off'
    field.spellcheck=false
  }
  const details=h('div','mf-control mf-criteria',mode,process,cls)
  const error=h('div','mf-error')
  const hint=control.placeholder||'完整窗口标题'
  control.dataset.role??=role
  control.ariaLabel||='窗口标题'
  function expand(on){
    details.hidden=!on
    toggle.setAttribute('aria-pressed',String(on))
    control.placeholder=on?'标题可选，所有已填条件须同时匹配':hint
  }
  function show(binding){
    control.value=typeof binding==='string'?binding:binding?.titleContains??binding?.title??''
    process.value=binding?.process??''
    cls.value=binding?.class??''
    mode.value=binding?.titleContains!==undefined?'titleContains':'title'
    expand(!!binding&&typeof binding==='object')
  }
  function update(){
    error.textContent=''
    const title=control.value
    if(!process.value&&!cls.value&&mode.value==='title')return change(title||undefined)
    const fields={}
    if(title)fields[mode.value]=title
    if(process.value)fields.process=process.value
    if(cls.value)fields.class=cls.value
    change(Object.keys(fields).length?fields:undefined)
  }
  for(const el of [control,mode,process,cls])el.oninput=update
  toggle.onclick=()=>{
    // Never hide active filters or silently discard them on collapse.
    if(!details.hidden&&(process.value||cls.value||mode.value!=='title')){
      error.textContent='清空进程名、窗口类并切回完整标题后可收起'
      return
    }
    expand(details.hidden)
    error.textContent=''
  }
  show(value)
  if(pick){
    const button=h('button','mf-pick',pickLabel)
    button.type='button'
    button.dataset.role=pickRole
    button.onclick=async()=>{
      button.disabled=true
      try{
        const selected=await pick({precise:!details.hidden})
        if(!selected||!button.isConnected)return
        show(selected)
        control.dispatchEvent(new Event('input',{bubbles:true}))
      }catch(e){error.textContent=e?.detail||'无法打开选择器，请手动输入'}
      finally{button.disabled=false}
    }
    line.append(button)
  }
  line.append(toggle)
  box.append(line,details,error)
  return box
}
