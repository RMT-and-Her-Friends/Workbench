import {h,icon} from '../../sdk/core.js'
import {tool,notify,role} from '../../sdk/workspace.js'
import {dialog,button,stepSchema,stepTitle} from './steps.js'
import {replacementRows,replacedText} from './replace-fields.js'
import {replacementChange} from './replace-change.js'
import {variableLinks} from './variable-links.js'
import {branches} from './action-links.js'

export function replacementTools({items,active,selected,save,rename}){
  return function controls(prefix,field,current){
    const local=prefix==='step',key=local?'Ctrl+H':'Ctrl+Shift+H'
    const name=prefix+'-replace'
    const toggle=tool('replace','展开替换 ('+key+')',()=>show(!row.hidden))
    toggle.dataset.role=name+'-toggle'
    const input=h('input')
    input.dataset.role=name
    input.ariaLabel=input.placeholder='替换为'
    input.autocomplete='off'
    input.spellcheck=false
    const one=button(name+'-one','替换',()=>preview(true))
    const all=button(name+'-all','全部替换',()=>preview(false))
    all.title='预览并选择要替换的内容'
    const row=h('div','mr-controls',icon('replace'),input,one,all)
    const search=field.parentElement
    search.after(row)
    if(local)field.after(toggle)
    else role('library-find-close').before(toggle)
    let cursor,range
    function show(hide=false){
      row.hidden=hide
      toggle.ariaExpanded=String(!hide)
      toggle.title=toggle.ariaLabel=(hide?'展开':'收起')+'替换 ('+key+')'
    }
    function reset(){
      show(true)
      input.value=''
      refresh()
    }
    function updateSelection(){
      const focus=!local&&current()
      const readOnly=focus&&(!focus.stepId||focus.stepId==='$output')
      one.disabled=!field.value||!!readOnly
      one.title=readOnly?'此结果仅供定位，请选择可替换的步骤':'预览单处替换'
    }
    function refresh(){
      all.disabled=!field.value
      updateSelection()
      cursor=null
      range='all'
    }
    field.addEventListener('input',refresh)
    input.oninput=refresh
    function preview(single){
      const query=field.value,replacement=input.value
      if(!query)return
      const item=active()
      const targets=local?[item]:items().filter(m=>m.kind==='macro')
      if(!targets.length)return notify('宏库中没有可替换的步骤。')
      const byId=new Map(items().map(m=>[m.id,m]))
      const path=m=>{
        const names=[]
        for(let next=m;next;next=byId.get(next.parent))names.unshift(next.name)
        return names.join(' / ')
      }
      const scope=h('select')
      scope.dataset.role='replace-scope'
      scope.ariaLabel='替换范围'
      scope.add(new Option(local?'当前宏':'整个宏库','all'))
      const selection=selected()
      if(local&&selection.size)scope.add(new Option('选中的步骤','selection'))
      if(!local){
        for(const folder of items().filter(m=>m.kind==='folder'))
          scope.add(new Option('文件夹 · '+path(folder),'folder:'+folder.id))
        for(const m of targets)scope.add(new Option('宏 · '+path(m),'macro:'+m.id))
      }
      scope.value=range
      if(!scope.value)scope.value='all'
      const check=h('input')
      check.type='checkbox'
      check.dataset.role='replace-check-all'
      check.onchange=()=>{
        for(const entry of entries)for(const b of entry.boxes)b.checked=check.checked
        update()
      }
      const selectAll=h('label','',check,'全选')
      const total=h('span')
      total.role='status'
      const list=h('div','mr-list'),error=h('p','ma-warning')
      error.dataset.role='replace-error'
      error.role='alert'
      const cancel=button('replace-cancel','取消',()=>d.close())
      const apply=button('replace-apply','确认替换',commit)
      apply.className='primary'
      const back=button('replace-prev','',()=>move(-1),'up'),forward=button('replace-next','',()=>move(1),'down')
      back.title=back.ariaLabel='上一个匹配项'
      forward.title=forward.ariaLabel='下一个匹配项'
      const header=h('div','mr-toolbar',scope,single?null:selectAll,total,...(single?[back,forward]:[]))
      const footer=h('div','ma-buttons',cancel,apply)
      const d=dialog('替换预览',h('div','mr-preview ma-preview',header,list,error,footer))
      let entries,occurrences,position,bindings,readOnlyStep
      function load(){
        const chosen=scope.value
        const owners=targets.filter(m=>{
          if(chosen==='all'||chosen==='selection'||chosen==='macro:'+m.id)return true
          for(let f=byId.get(m.parent);f;f=byId.get(f.parent))if(chosen==='folder:'+f.id)return true
          return false
        })
        const subset=chosen==='selection'?selection:undefined
        const rows=replacementRows(owners,query,{schema:stepSchema,selected:subset,action:id=>byId.get(id)?.action})
        occurrences=rows.flatMap(row=>row.matches.map(match=>({row,match})))
        const focus=current()
        position=occurrences.findIndex(({row})=>row.item.id===focus?.ownerId&&row.node.id===focus.stepId)
        if(cursor&&chosen===range&&focus?.stepId===cursor.stepId&&focus?.ownerId===cursor.ownerId){
          const next=occurrences.findIndex(({row,match})=>row.item===cursor.item&&row.node===cursor.node&&
            JSON.stringify(row.path)===cursor.path&&row.before===cursor.value&&match.start===cursor.offset)
          if(next>=0)position=next
        }
        // A search hit can be just a variable binding or an action label.
        // Do not start a single replacement in another step by accident.
        readOnlyStep=single&&!local&&focus&&position<0&&chosen==='all'
        if(readOnlyStep)occurrences=[]
        position=Math.max(0,position)
        bindings=matchingVariables(owners,query,subset)
        draw(single?null:rows)
      }
      function move(delta){
        position=(position+delta+occurrences.length)%occurrences.length
        draw()
      }
      function draw(rows){
        entries=[]
        list.replaceChildren()
        const currentMatch=occurrences[position]
        if(single)rows=currentMatch?[currentMatch.row]:[]
        back.disabled=forward.disabled=occurrences.length<2
        let owner
        for(const row of rows){
          if(row.item!==owner){
            owner=row.item
            list.append(h('strong','mr-owner',path(owner)))
          }
          const matches=single?[currentMatch.match]:row.matches
          const title=[row.order,row.node.kind==='comment'?'注释行':stepTitle(row.node),row.label]
          if(row.disabled)title.push('已禁用')
          const group=h('div','mr-field'),checks=h('div','mr-checks')
          const boxes=matches.map((match,i)=>{
            const box=h('input')
            box.type='checkbox'
            box.checked=true
            Object.assign(box.dataset,{role:'replace-match',ownerId:row.item.id,stepId:row.node.id})
            box.onchange=update
            checks.append(h('label','',box,matches.length>1?'第 '+(i+1)+' 处':title.join(' · ')))
            return box
          })
          if(matches.length>1)group.append(h('div','mr-label',title.join(' · ')))
          const diff=h('div','mr-diff')
          group.append(checks,diff)
          entries.push({row,boxes,matches,diff})
          list.append(group)
        }
        if(readOnlyStep)list.append(h('p','mr-empty','所选步骤没有可替换的文本。'))
        if(bindings.length){
          const vars=h('div','mr-bindings',h('strong','','变量绑定'),h('p','','变量需单独重命名，确认时会列出完整影响范围。'))
          for(const link of bindings){
            const origin=link.branch||link.frameOrder
            const where=link.owner?[path(link.owner),origin].filter(Boolean).join(' · '):'整个宏库'
            const b=button('replace-rename','重命名',()=>{
              d.close()
              rename(link,suggestName(link,query,replacement))
            })
            vars.append(h('div','',h('span','',link.path,h('small','',where)),b))
          }
          list.append(vars)
        }
        if(!entries.length&&!bindings.length&&!readOnlyStep)list.append(h('p','mr-empty','此范围内没有可替换的文本。'))
        list.scrollTop=0
        update()
      }
      function update(){
        let n=0,changed=false
        error.textContent=''
        for(const entry of entries){
          const {row,matches,boxes,diff}=entry
          const chosen=matches.filter((_,i)=>boxes[i].checked)
          entry.matchesChosen=chosen
          n+=chosen.length
          diff.classList.toggle('mr-excluded',!chosen.length)
          drawDiff(diff,row.before,replacement,chosen.length?chosen:matches)
          if(!chosen.length)continue
          try{if(replacedText(row,replacement,chosen)!==row.before)changed=true}
          catch(e){error.textContent=row.order+' · '+e.message}
        }
        check.checked=n>0&&n===occurrences.length
        check.indeterminate=n>0&&!check.checked
        selectAll.hidden=!occurrences.length
        total.textContent=single&&occurrences.length?(position+1)+' / '+occurrences.length:'已选 '+n+' / '+occurrences.length+' 处'
        if(!changed&&n&&!error.textContent)error.textContent='替换前后内容相同。'
        apply.disabled=!changed||!!error.textContent
      }
      async function commit(){
        if(d.inert||apply.disabled)return
        d.inert=true
        try{
          const change=replacementChange(entries.map(e=>({row:e.row,matches:e.matchesChosen})),replacement)
          await save(change)
          cursor=null
          range=scope.value
          if(single&&position+1<occurrences.length){
            const {row,match}=occurrences[position]
            const next=occurrences[position+1],same=next.row===row
            cursor={...current(),item:next.row.item,node:next.row.node,path:JSON.stringify(next.row.path),
              value:same?change.patches[0].after:next.row.before,
              offset:next.match.start+(same?replacement.length-(match.end-match.start):0)}
          }
          d.close()
          notify('已替换 '+change.owners.length+' 个宏中的 '+change.count+' 处内容，可在相关宏中撤销。')
        }catch(e){error.textContent=e.detail||e.message}
        finally{d.inert=false}
      }
      d.oncancel=e=>{if(d.inert)e.preventDefault()}
      scope.onchange=load
      load()
    }
    reset()
    return {show,reset,toggle,updateSelection}
  }
}

function matchingVariables(owners,query,subset){
  const nodes=new Set()
  function include(node){
    nodes.add(node)
    for(const list of Object.values(branches(node)))list.forEach(include)
  }
  subset?.forEach(include)
  const term=query.toLowerCase()
  return variableLinks(owners).filter(link=>link.path.toLowerCase().includes(term)&&
    (!subset||link.refs.some(ref=>nodes.has(ref.node))))
}
function suggestName(link,query,replacement){
  if(query.toLowerCase()===link.path.toLowerCase()){
    const prefix=link.path.slice(0,-link.name.length)
    return replacement.startsWith(prefix)?replacement.slice(prefix.length):replacement
  }
  const literal=query.replace(/[.*+?^$()|[\]\\]/g,'\\$&')
  return link.name.replace(new RegExp(literal,'gi'),()=>replacement)
}

function drawDiff(host,text,replacement,matches){
  const before=h('div','mr-before'),after=h('div','mr-after')
  let offset=0
  for(const {start,end} of matches){
    const gap=text.slice(offset,start)
    const context=gap.length>100?gap.slice(0,35)+'…'+gap.slice(-45):gap
    before.append(context,h('mark','',text.slice(start,end)))
    after.append(context)
    if(replacement)after.append(h('mark','',replacement))
    offset=end
  }
  const tail=text.slice(offset)
  const end=tail.length>90?tail.slice(0,90)+'…':tail
  before.append(end)
  after.append(end)
  if(!after.textContent)after.append(h('em','','（空）'))
  host.replaceChildren(before,after)
}
