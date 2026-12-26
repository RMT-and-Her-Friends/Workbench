import {h,icon} from '../dom.js'
import {find,role,notify} from '../ai/controls.js'
import {suggestions} from './fields.js'
import {side,openSide,dismissOverlay,insideSide,selectPanel} from '../views/sidebars.js'

export function macroSidebar({categories,symbol,output}){
  const actions=find('#ms-actions'),vars=find('#ms-vars'),search=role('macro-search')
  const results=find('.ms-results'),target=find('.ms-target')
  const folded=new Set()
  let append,branch,steps,field

  function cancel(){
    branch=null
    target.hidden=true
  }
  function dismiss(){
    const handled=!!branch
    cancel()
    if(field){field=null;refreshVariables()}
    return handled
  }
  target.querySelector('button').onclick=cancel
  side.addEventListener('sideclose',cancel)
  side.addEventListener('panelchange',()=>{
    if(actions.hidden)cancel()
    refreshVariables()
  })
  document.addEventListener('pointerdown',e=>{
    if(insideSide(e.target))return
    if(field&&field!==e.target){field=null;refreshVariables()}
  })
  function pick(insert,prefix){
    openSide()
    selectPanel('ms-actions')
    cancel()
    if(prefix){
      branch=insert
      const label=prefix.endsWith('.A')?'满足条件':'否则'
      target.firstChild.textContent='添加到 '+prefix.slice(0,-2)+' · '+label
      target.hidden=false
    }
    search.focus()
    search.select()
  }
  function choose(spec){
    const insert=branch||append
    if(!insert||actions.inert)return
    cancel()
    if(search.value){
      search.value=''
      catalog()
    }
    dismissOverlay()
    insert(spec)
  }
  function catalog(){
    const query=search.value.trim().toLowerCase()
    const flow={kind:'if',title:'条件判断',description:'根据变量值执行不同分支'}
    const groups=document.createDocumentFragment()
    for(const [label,items] of [['流程控制',[flow]],...categories]){
      const rows=[]
      for(const spec of items){
        const title=spec.title||spec.rawName
        if(query&&![title,spec.description,spec.rawName,label,spec.plugin].some(s=>s?.toLowerCase().includes(query)))continue
        const b=h('button','ms-action',icon(symbol(spec)),h('span','',title),spec.blocked?h('small','','已禁止'):icon('plus'))
        b.dataset.macroTool=spec.name||'if'
        b.title=[spec.description||title,spec.rawName].filter(Boolean).join('\n')
        b.disabled=!!spec.blocked
        b.onclick=()=>choose(spec)
        rows.push(b)
      }
      if(!rows.length)continue
      const heading=h('summary','',icon('down'),h('span','',label),h('small','',rows.length))
      const group=h('details','',heading,...rows)
      group.open=!!query||!folded.has(label)
      group.ontoggle=()=>{
        if(query||!group.isConnected)return
        if(group.open)folded.delete(label)
        else folded.add(label)
      }
      groups.append(group)
    }
    results.replaceChildren(groups)
    if(!results.children.length)results.append(h('p','ms-empty','没有找到匹配的动作'))
    results.scrollTop=0
  }
  search.oninput=catalog
  search.onkeydown=e=>{
    if(e.key==='Enter'&&!e.isComposing&&!e.repeat)results.querySelector('details[open] button:enabled')?.click()
  }

  // A bound input knows which outputs are available before it in this branch.
  document.addEventListener('focusin',e=>{
    if(insideSide(e.target))return
    const next=e.target.matches('.mc-steps input[list]')?e.target:null
    if(field===next)return
    field=next
    refreshVariables()
  })
  async function usePath(path,b){
    if(field?.isConnected&&!field.closest('[inert]')){
      const input=field
      input.value=path
      input.dispatchEvent(new Event('input',{bubbles:true}))
      dismissOverlay()
      input.focus()
      return
    }
    try{await navigator.clipboard.writeText(path);notify('已复制 '+path)}
    catch{
      window.getSelection().selectAllChildren(b.firstChild)
      notify('已选中变量路径，按 Ctrl+C 复制')
    }
  }
  function refreshVariables(){
    if(vars.hidden)return
    const allowed=field?.isConnected?new Set([...field.list.options].map(o=>o.value)):null
    const groups=document.createDocumentFragment()
    function visit(list,prefix=''){
      for(const [index,step] of list.entries()){
        if(step.disabled)continue
        const order=prefix+(index+1)
        if(step.kind==='if'){
          visit(step.then,order+'.A')
          visit(step.else,order+'.B')
        }else if(step.saveAs){
          const block=h('div','ms-source',h('h3','',order+' · '+(step.title||step.rawName)))
          const nested=[]
          for(const path of suggestions([output(step)])){
            if(allowed&&!allowed.has(path))continue
            const b=h('button','ms-var',h('span','',path),icon(allowed?'plus':'copy'))
            b.dataset.varPath=path
            b.title=(allowed?'填入 ':'复制 ')+path
            b.onclick=()=>usePath(path,b)
            if(path.split('.').length>2)nested.push(b)
            else block.append(b)
          }
          if(nested.length)block.append(h('details','ms-nested',h('summary','',icon('down'),'嵌套字段 · '+nested.length),...nested))
          if(block.children.length>1)groups.append(block)
        }
      }
    }
    if(steps)visit(steps)
    vars.replaceChildren(groups)
    if(vars.children.length)vars.prepend(h('p','ms-hint',allowed?'点击路径填入当前参数':'点击路径复制，或先选中变量输入框'))
    else vars.append(h('div','ms-empty',icon('layers'),h('strong','',allowed?'此处没有可用变量':'还没有变量'),
      h('p','','在前面的动作中填写「保存结果到」，就能在这里引用结果。')))
  }
  return {
    catalog,pick,dismiss,refreshVariables,
    bind(insert,list){
      cancel()
      append=insert
      steps=list
      field=null
      refreshVariables()
    },
    state(enabled,busy){
      actions.inert=!enabled||busy
      if(busy)dismiss()
    },
    reset(){
      dismiss()
      if(search.value){search.value='';catalog()}
      results.scrollTop=0
    },
  }
}
