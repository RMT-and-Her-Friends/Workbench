import {h,icon} from '../../sdk/core.js'
import {find,tool,notify} from '../../sdk/workspace.js'
import {copySteps} from './expand.js'
import {stepSelection,removeSteps,shiftSteps,moveSteps} from './selection.js'
import {pasteWarnings} from './paste-check.js'
import {snapshotClipboard,resolveClipboard} from './clipboard-links.js'
import {groupSteps,ungroupSteps} from './groups.js'

const commands=[
  ['up','up','上移'],['down','down','下移'],
  ['copy','copy','复制到工作台 (Ctrl+C)'],['cut','cut','剪切 (Ctrl+X)'],
  ['paste','paste','在选中步骤后粘贴 (Ctrl+V)'],['duplicate','duplicate','创建副本'],
  ['enable','check','启用'],['disable','disable','禁用'],
  ['group','folder-plus','分组 (Ctrl+G)'],['ungroup','ungroup','取消分组 (Ctrl+Shift+G)'],
  ['extract','layers','封装为自定义动作'],['delete','trash','删除 (Delete)'],['clear','close','取消选择 (Esc)']
]

export function batchEditor({uuid,change,render,extract,isLoop,lookupMacro,getBindings,targets,dialog,button}){
  const links={lookupMacro,getBindings,targets}
  const selection=stepSelection(),cards=new Map(),buttons={}
  const host=find('.mc-steps'),count=h('strong'),bar=h('div','mc-batch',count)
  bar.dataset.role='batch-bar'
  bar.hidden=true
  bar.role='group'
  bar.ariaLabel='批量操作'
  host.before(bar)
  for(const [name,glyph,label] of commands){
    const b=tool(glyph,label,()=>run(name))
    b.dataset.role='batch-'+name
    if(name==='extract'||name==='group')b.append(name==='extract'?'封装':'分组')
    buttons[name]=b
    bar.append(b)
  }
  let item,busy=false,clipboard,drag,redraw=false
  const entries=()=>item?selection.entries(item.steps):[]
  function range(rows){
    const first=rows[0]
    if(first&&rows.every((r,i)=>r.list===first.list&&r.index===first.index+i))
      return {list:first.list,start:first.index,end:rows.at(-1).index}
  }
  function paint(){
    const rows=entries(),selected=new Set(rows.map(r=>r.node))
    for(const [node,{card,seq}] of cards){
      const on=selected.has(node)
      if(on)card.dataset.selected='true'
      else delete card.dataset.selected
      seq.ariaPressed=String(on)
    }
    host.toggleAttribute('data-clipboard',!!clipboard&&!busy)
    bar.hidden=busy||rows.length<2
    if(bar.hidden)return
    count.textContent='已选 '+rows.length+' 步'
    buttons.paste.disabled=!clipboard
    buttons.ungroup.hidden=!rows.some(r=>r.node.kind==='group')
    buttons.up.disabled=!rows.some(r=>r.index>0&&!selected.has(r.list[r.index-1]))
    buttons.down.disabled=!rows.some(r=>r.index+1<r.list.length&&!selected.has(r.list[r.index+1]))
    buttons.enable.disabled=!rows.some(r=>r.node.kind!=='comment'&&r.node.disabled)
    buttons.disable.disabled=!rows.some(r=>r.node.kind!=='comment'&&!r.node.disabled)
    buttons.extract.disabled=!range(rows)
    buttons.extract.title=buttons.extract.disabled?'请在同一分支选择连续步骤':'封装为自定义动作'
  }
  function clear(){
    selection.reset()
    paint()
  }
  function bind(active){
    if(active!==item)selection.reset()
    item=active?.kind==='macro'?active:null
    cards.clear()
    drag=null
    redraw=true
  }
  function state(locked){
    if(busy===locked&&!redraw)return
    redraw=false
    busy=locked
    if(busy)selection.reset()
    paint()
  }
  function finish(nodes,focus){
    selection.select(nodes)
    change()
    render()
    if(focus)cards.get(focus)?.card.scrollIntoView({block:'nearest'})
  }
  function paste(source,list,index){
    if(!source)return
    const destination={...links,item,list,index}
    const plan=choices=>resolveClipboard(source,destination,choices)
    let result
    try{result=plan()}catch(error){return notify(error.message)}
    if(result.nodes)return insert(result.nodes,list,index)
    const before=JSON.stringify(item.steps),error=h('p','ma-warning'),fields=h('div','ma-body')
    const original=h('textarea')
    original.readOnly=true
    original.ariaLabel='原始步骤'
    original.rows=7
    original.value=JSON.stringify(source.nodes,null,2)
    const cancel=button('paste-cancel','取消',()=>d.close())
    const confirm=button('paste-confirm','确认粘贴',submit)
    confirm.className='primary'
    const d=dialog('核对粘贴引用',h('div','ma-preview',
      h('strong','','粘贴到「'+item.name+'」 · 第 '+(index+1)+' 步'),
      fields,error,h('div','ma-body',h('details','',h('summary','','查看原始步骤，取消后仍保留在工作台剪贴板'),original)),
      h('div','ma-buttons',cancel,confirm)))
    let choices=new Map()
    const controls=new Map()
    function show(){
      controls.clear()
      error.textContent=result.errors.join(' ')
      fields.replaceChildren()
      for(const {key,text,options} of result.questions){
        const choice=h('select')
        choice.dataset.role='paste-binding'
        choice.add(new Option(options.length?'请选择…':'没有可用目标，请先恢复原宏',''))
        for(const [value,label] of options)choice.add(new Option(label,value))
        choice.value=choices.get(key)??''
        controls.set(key,choice)
        fields.append(h('label','ma-card',text,choice))
      }
      confirm.disabled=result.questions.some(q=>!q.options.length)
    }
    function submit(){
      if(busy||item!==destination.item||clipboard!==source||JSON.stringify(item.steps)!==before){
        error.textContent='粘贴位置已改变，请取消后重新粘贴。'
        return
      }
      try{
        if(plan(choices).stamp!==result.stamp){
          choices.clear()
          result=plan()
          show()
          error.textContent='目标定义已变化，请重新核对。'
          return
        }
        const selected=new Map()
        for(const [key,select] of controls){
          if(!select.value){
            error.textContent='请为每一项选择目标。'
            return select.focus()
          }
          selected.set(key,select.value)
        }
        result=plan(selected)
        choices=selected
        if(!result.nodes)return show()
      }catch(e){error.textContent=e.message;return}
      d.close()
      insert(result.nodes,list,index)
    }
    show()
    cancel.focus()
  }
  function insert(source,list,index){
    const copies=copySteps(source,uuid)
    const warnings=pasteWarnings(item,list,index,copies,{isLoop})
    list.splice(index,0,...copies)
    finish(copies,copies[0])
    if(warnings.length){
      const card=cards.get(copies[0]).card
      const note=warnings.length===1?h('div','mc-paste-note',warnings[0]):
        h('details','mc-paste-note',h('summary','','粘贴的步骤有 '+warnings.length+' 项需要核对'),
          ...warnings.map(text=>h('div','',text)))
      note.dataset.role='paste-warnings'
      card.append(note)
      card.scrollIntoView({block:'nearest'})
    }
  }
  function run(name){
    if(!item||busy)return
    const rows=entries(),nodes=rows.map(r=>r.node),last=rows.at(-1)
    if(name==='all'){
      selection.all(item.steps)
      paint()
      return
    }
    if(name==='clear')return clear()
    if(name==='paste'){
      const list=last?.list??item.steps
      return paste(clipboard,list,last?last.index+1:list.length)
    }
    if(!last)return
    if(name==='group'){
      const groups=groupSteps(rows,uuid)
      finish(groups,groups[0])
      if(groups.length>1)notify('为保留原执行顺序，已按连续范围创建 '+groups.length+' 个分组。')
      return
    }
    if(name==='ungroup')return ungroup(rows)
    if(name==='duplicate'){
      const copies=copySteps(nodes,uuid)
      // Duplicate each contiguous run in place, including inside branches.
      for(let end=rows.length;end>0;){
        const {list,index}=rows[end-1]
        let start=end-1
        while(start&&rows[start-1].list===list&&rows[start-1].index===rows[start].index-1)start--
        list.splice(index+1,0,...copies.slice(start,end))
        end=start
      }
      return finish(copies,copies[0])
    }
    if(name==='extract'){
      const selected=range(rows)
      if(selected)extract(selected)
      return
    }
    if(name==='copy'||name==='cut'){
      // The in-memory clipboard is independent of the source and never
      // publishes macro parameters or file paths to other applications.
      try{clipboard=snapshotClipboard(nodes,item,links)}
      catch(error){return notify('步骤未移除。'+error.message)}
      if(name==='copy'){
        paint()
        notify('已复制 '+nodes.length+' 步，可在其他宏中按 Ctrl+V 粘贴。')
        return
      }
    }
    if(name==='delete'||name==='cut'){
      removeSteps(rows)
      return finish([])
    }
    if(name==='up'||name==='down'){
      if(shiftSteps(rows,name==='up'?-1:1))finish(nodes,name==='up'?nodes[0]:last.node)
      return
    }
    if(name==='enable'||name==='disable'){
      const disabled=name==='disable'
      for(const n of nodes)if(n.kind!=='comment'&&!!n.disabled!==disabled)n.disabled=disabled
      finish(nodes)
    }
  }
  function ungroup(rows){
    if(busy||!rows.some(r=>r.node.kind==='group'))return
    const children=ungroupSteps(rows,uuid)
    finish(children,children[0])
  }
  function canRun(name){
    if(!item||busy)return false
    if(name==='paste')return !!clipboard
    if(name==='all')return true
    if(['copy','cut'].includes(name)&&!window.getSelection().isCollapsed)return false
    return !!entries().length
  }
  function register(node,card,head,seq,grip){
    cards.set(node,{card,seq})
    seq.title='点序号选择步骤，按 Shift 连选，Ctrl+A 全选'
    seq.ariaLabel='选择步骤 '+seq.textContent
    head.addEventListener('click',e=>{
      if(busy||e.target.closest('.mc-actions,[data-role=macro-breakpoint]'))return
      const toggle=e.ctrlKey||e.metaKey,range=e.shiftKey
      if(!range&&!toggle&&!seq.contains(e.target)){
        if(node.kind==='group')selection.select([node])
        else selection.focus(node)
        paint()
        return
      }
      e.preventDefault()
      e.stopPropagation()
      selection.pick(item.steps,node,{range,toggle:toggle||!range})
      paint()
    },true)
    grip.ondragstart=e=>{
      if(busy)return e.preventDefault()
      if(!entries().some(r=>r.node===node)){
        selection.select([node])
        paint()
      }
      drag=entries()
      e.dataTransfer.effectAllowed='move'
      e.dataTransfer.setData('text/plain',node.id)
    }
    grip.ondragend=()=>{
      drag=null
      for(const target of host.querySelectorAll('.mc-over'))target.classList.remove('mc-over')
    }
  }
  function dropTarget(target,list,index){
    const allowed=()=>drag&&!busy&&!drag.some(r=>cards.get(r.node).card.parentElement.contains(target))
    target.ondragover=e=>{
      if(!allowed())return
      e.preventDefault()
      target.classList.add('mc-over')
    }
    target.ondragleave=e=>{if(!target.contains(e.relatedTarget))target.classList.remove('mc-over')}
    target.ondrop=e=>{
      e.preventDefault()
      target.classList.remove('mc-over')
      if(!allowed())return
      const rows=drag
      drag=null
      if(moveSteps(rows,list,index))finish(rows.map(r=>r.node),rows[0].node)
    }
  }
  function appendButton(list){
    const b=h('button','mc-append-paste',icon('paste'),'粘贴')
    b.dataset.role='batch-append'
    b.title='将已复制的步骤粘贴到这里'
    b.onclick=()=>{if(item&&!busy&&b.isConnected)paste(clipboard,list,list.length)}
    return b
  }
  return {bind,state,run,canRun,clear,register,dropTarget,appendButton,ungroup,
    selected:()=>new Set(entries().map(r=>r.node))}
}
