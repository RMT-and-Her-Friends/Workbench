import {h} from '../../sdk/core.js'

// Keep the ordinary JSON editor authoritative. A typed row is applied in
// one input event, so drafts, variable links and undo follow the same path.
export function rowVariants(rule){
  const variants=rule?.items?.oneOf
  if(rule?.type!=='array'||!Array.isArray(variants)||!variants.length||variants.length>32)return
  const byType=new Map()
  for(const variant of variants){
    const tag=variant?.properties?.type?.const
    if(typeof tag!=='string'||!tag||byType.has(tag)||variant.type!=='object')return
    const {type,...properties}=variant.properties
    const required=Array.isArray(variant.required)?variant.required.filter(k=>k!=='type'):[]
    byType.set(tag,{title:typeof variant.title==='string'?variant.title:tag,parameters:{type:'object',properties,required}})
  }
  return byType
}

export function rowEditor({control,variants,rule,group,pickers,parseLiteral,fields,validateArgs,defaults}){
  const box=h('div','mf-rows'),list=h('div','mf-items'),actions=h('div','mf-bindings'),form=h('div','mf-row-editor')
  const raw=h('details','mf-raw',h('summary','','编辑 JSON'),control)
  const hint=h('div','mf-error')
  const type=h('select')
  type.ariaLabel='项目类型'
  type.dataset.role='row-type'
  for(const [tag,variant]of variants)type.add(new Option(variant.title,tag))
  function button(title,role,click){
    const b=h('button','mf-pick',title)
    b.type='button'
    b.dataset.role='row-'+role
    b.onclick=click
    return b
  }
  const add=button('添加一项','add',()=>edit(type.value))
  actions.append(type,add)
  box.append(list,actions,form,hint,raw)
  function read(){
    const {value,error}=parseLiteral(control.value.trim()||'[]','json')
    return !error&&Array.isArray(value)?value:null
  }
  function write(items){
    control.value=JSON.stringify(items,null,2)
    control.dispatchEvent(new Event('input',{bubbles:true}))
  }
  function close(){
    form.replaceChildren()
    actions.hidden=list.hidden=false
    hint.textContent=''
  }
  function edit(tag,index){
    const variant=variants.get(tag),items=read()
    if(!items||!variant)return
    const spec={group,parameters:variant.parameters}
    const args=index===undefined?defaults(spec):{...items[index]}
    delete args.type
    const draft={args}
    const editor=fields(draft,spec,()=>{hint.textContent=''},pickers)
    const apply=button(index===undefined?'加入列表':'保存修改','apply',()=>{
      const issue=validateArgs(draft,spec)
      if(issue){hint.textContent=issue;return}
      const item={type:tag,...draft.args}
      if(index===undefined)items.push(item)
      else items[index]=item
      write(items)
    })
    const cancel=button('取消','cancel',close)
    const title=(index===undefined?'添加':'修改第 '+(index+1)+' 项 · ')+variant.title
    form.replaceChildren(h('strong','',title),editor,h('div','mf-bindings',apply,cancel))
    actions.hidden=list.hidden=true
    raw.open=false
    editor.querySelector('input,textarea,select')?.focus()
  }
  function render(){
    close()
    const items=read()
    list.replaceChildren()
    add.disabled=!items||items.length>=(rule.maxItems??256)
    if(!items){raw.open=true;return}
    items.forEach((item,i)=>{
      const variant=variants.get(item?.type)
      const summary=Object.entries(item&&typeof item==='object'?item:{}).filter(([k])=>k!=='type')
        .map(([,v])=>typeof v==='string'?v:JSON.stringify(v)).join(' · ')
      const caption=h('span','',String(i+1)+'　'+(variant?.title??'自定义')+'　'+summary)
      caption.title=summary
      list.append(h('div','mf-row',caption,
        variant?button('编辑','edit',()=>edit(item.type,i)):null,
        button('移除','remove',()=>write(items.filter((_,j)=>i!==j)))))
    })
  }
  control.addEventListener('input',render)
  render()
  return box
}
