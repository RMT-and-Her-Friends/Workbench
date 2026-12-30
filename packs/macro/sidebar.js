import {listen} from './bridge.js'
import {h,icon} from '../../sdk/core.js'
import {find,role,notify,detail,tool,side,openSide,dismissOverlay,insideSide,selectPanel} from '../../sdk/workspace.js'
import {request} from './bridge.js'
import {suggestions,parseLiteral} from './fields.js'
import {caughtError} from './failure.js'
import {palettePreferences,paletteRows} from './palette.js'

// Clipped previews and omitted images are not JSON. Never write them back.
function literal(preview){
  try{return JSON.parse(preview)}catch{return undefined}
}

// Runtime edits never touch the saved macro or its drafts.
function editValue(title,path,preview,apply,remove=false){
  const d=h('dialog'),form=h('form'),error=h('p','mc-warning')
  d.id='ms-editor'
  d.ariaLabel=title
  const name=h('input'),input=h('textarea'),type=h('small')
  name.dataset.role='var-editor-name'
  input.dataset.role='var-editor-value'
  name.autocomplete=input.autocomplete='off'
  name.spellcheck=input.spellcheck=false
  input.rows=4
  input.value=preview??''
  name.placeholder='例如 计数'
  input.placeholder='例如 0、true、"文本" 或 {"次数":1}'
  let parsed
  input.oninput=()=>{
    parsed=parseLiteral(input.value)
    const {value}=parsed
    error.textContent=remove?'':parsed.error||''
    if(parsed.error){type.textContent='';return}
    type.textContent=value===null?'空值':Array.isArray(value)?'数组':
      ({string:'文本',boolean:'布尔值',number:'数字',object:'对象'})[typeof value]
  }
  input.oninput()
  form.append(h('h2','',title))
  if(path)form.append(h('p','',path))
  else form.append(h('label','','变量名',name))
  if(remove)form.append(h('p','','删除后，所有宏都将无法再读取这个值。'))
  else form.append(h('label','','变量值',type,input),h('p','','按 JSON 解析，其他内容按原文保存。数字文本请加双引号。'))
  const cancel=h('button','','取消'),save=h('button',remove?'danger':'primary',remove?'删除':'保存')
  save.dataset.role=remove?'shared-delete-ok':'var-editor-save'
  cancel.type='button'
  cancel.onclick=()=>d.close()
  error.setAttribute('role','alert')
  form.append(error,h('footer','',cancel,save))
  form.onsubmit=async event=>{
    event.preventDefault()
    if(save.disabled)return
    const key=name.value.trim()
    if(!path&&(!key||/[.\p{Cc}]/u.test(key))){
      error.textContent='请填写变量名，不能含点号或控制字符。'
      name.focus()
      return
    }
    if(!remove&&parsed.error){
      error.textContent=parsed.error
      return
    }
    form.inert=save.disabled=true
    try{
      const message=await apply(key,parsed.value)
      if(!message)d.close()
      else error.textContent=message
    }catch(e){error.textContent=detail(e)}
    finally{form.inert=save.disabled=false}
  }
  d.oncancel=e=>{if(save.disabled)e.preventDefault()}
  d.onclose=()=>d.remove()
  d.append(form)
  side.append(d)
  d.showModal()
  if(path&&!remove)input.select()
}

export function macroSidebar({categories,symbol,output,branches,stepTitle,links}){
  const actions=find('#ms-actions'),vars=find('#ms-vars'),search=role('macro-search')
  const results=find('.ms-results'),target=find('.ms-target')
  const prefs=palettePreferences(()=>globalThis.workspaceStorage)
  let mode='all'
  const filters=['all','favorites','recent'].map(name=>role('macro-filter-'+name))
  for(const button of filters)button.onclick=()=>{
    mode=button.dataset.role.slice('macro-filter-'.length)
    for(const tab of filters)tab.ariaPressed=String(tab===button)
    catalog()
  }
  // A redraw replaces the insertion callbacks and their variable scopes.
  // Keep only the user's choice of list across renders, never a callback.
  const removed=Symbol('removed branch')
  let destinations=new Map(),branch,steps,field,snapshot,finished
  const loopButtons=new Map()
  const isolated=new WeakMap()
  function scope(){
    return field?.isConnected?isolated.get(field.closest('[data-inline]')):undefined
  }
  function inputPaths(){
    const inline=scope()
    if(!inline)return parameters
    const names=new Set([...(inline.action?.inputs??[]).map(p=>p.name),...Object.keys(inline.args)])
    return [...names].map(name=>'参数.'+name)
  }
  const values=h('div','ms-values')
  values.dataset.role='macro-debug-vars'
  let shared,sharedPaths=[]
  let customActions=[],parameters=[]
  const live=h('div','ms-values')
  live.dataset.role='macro-shared-vars'

  function updateLoopButtons(){
    const inLoop=destinations.get(branch)?.inLoop
    for(const [button,spec] of loopButtons){
      button.disabled=!!spec.blocked||!inLoop
      button.title=button.disabled?'请先点击循环内的「添加动作」。\n'+spec.description:spec.description
    }
  }
  function selectBranch(list){
    branch=list===steps?null:list
    if(branch&&!destinations.has(branch))branch=removed
    target.hidden=!branch
    if(branch)target.firstChild.textContent=branch===removed?'原分支已移除，请重新选择添加位置':'添加到 '+destinations.get(branch).label
    updateLoopButtons()
  }
  function cancel(){selectBranch(null)}
  function dismiss(){
    const handled=!!branch
    cancel()
    if(field){field=null;refreshVariables()}
    return handled
  }
  target.querySelector('button').onclick=cancel
  listen(side,'sideclose',cancel)
  listen(side,'panelchange',()=>{
    if(actions.hidden)cancel()
    refreshVariables()
  })
  listen(document,'pointerdown',e=>{
    if(insideSide(e.target))return
    if(field&&field!==e.target){field=null;refreshVariables()}
  })
  function pick(list){
    openSide()
    selectPanel('ms-actions')
    selectBranch(list)
    search.focus()
    search.select()
  }
  function choose(spec,id){
    if(actions.inert)return
    const destination=destinations.get(branch??steps)
    if(!destination)return notify('请先选择添加动作的位置。')
    if(spec.loopOnly&&!destination.inLoop)return
    cancel()
    dismissOverlay()
    destination.insert(spec)
    prefs.remember(id)
    if(search.value||mode==='recent'){
      search.value=''
      catalog()
    }
  }
  function actionRow({spec,id,title,location}){
    const name=h('span','ms-name',title)
    if(mode!=='all')name.append(h('span','ms-location',location))
    const b=h('button','ms-action',icon(symbol(spec)),name,spec.blocked?h('small','','已禁止'):icon('plus'))
    b.dataset.macroTool=spec.name||spec.kind
    if(spec.customId)b.dataset.customAction=spec.customId
    b.title=[spec.description||title,spec.rawName].filter(Boolean).join('\n')
    b.disabled=!!spec.blocked
    if(spec.loopOnly)loopButtons.set(b,spec)
    b.onclick=()=>choose(spec,id)
    const star=tool('star','',()=>{
      prefs.toggleFavorite(id)
      if(mode==='favorites'){
        const next=row.nextElementSibling||row.previousElementSibling
        if(spec.loopOnly)loopButtons.delete(b)
        row.remove()
        if(!next)catalog()
        const focus=next?.querySelector('.ms-favorite')||search
        focus.focus({preventScroll:true})
      }else updateStar()
    })
    star.className='ms-favorite'
    star.dataset.role='macro-favorite'
    function updateStar(){
      const saved=prefs.favorites.has(id)
      star.ariaPressed=String(saved)
      star.title=star.ariaLabel=(saved?'取消收藏':'收藏')+'「'+title+'」'
    }
    updateStar()
    const row=h('div',mode==='all'?'ms-row':'ms-row ms-shortcut',b,star)
    return row
  }
  function catalog(){
    const query=search.value.trim().toLowerCase()
    loopButtons.clear()
    function render(row,depth=0){
      if(row.spec)return actionRow(row)
      const {key,label,folderId,items,count}=row
      const heading=h('summary','',icon('down'),folderId?icon('folder'):null,h('span','',label),h('small','',count))
      heading.title=label
      const group=h('details','',heading,...items.map(item=>render(item,depth+1)))
      if(folderId){
        group.dataset.actionFolder=folderId
        if(depth<=5)group.className='ms-folder'
      }
      group.open=!!query||!prefs.folded.has(key)
      group.ontoggle=()=>{
        if(query||!group.isConnected)return
        prefs.fold(key,!group.open)
      }
      return group
    }
    const rows=paletteRows(categories,customActions,prefs,mode,query)
    results.replaceChildren(...rows.map(row=>render(row)))
    updateLoopButtons()
    if(!rows.length){
      const tip=query?'没有找到匹配的动作':mode==='favorites'?'点击动作旁的星标即可收藏':mode==='recent'?'添加过的动作会显示在这里':'暂无可用动作'
      results.append(h('p','ms-empty',tip))
    }
    results.scrollTop=0
  }
  search.oninput=catalog
  function insertFirst(){
    Array.from(results.querySelectorAll('.ms-action:enabled')).find(b=>b.getClientRects().length)?.click()
  }
  function leaveSearch(){
    dismiss()
    search.value=''
    catalog()
    find('#macro-workspace').focus({preventScroll:true})
  }

  // A bound input knows which outputs are available before it in this branch.
  listen(document,'focusin',e=>{
    if(insideSide(e.target))return
    const next=e.target.matches('.mc-steps input[list]')?e.target:null
    if(!field&&!next)return
    field=next
    sharedOptions()
    refreshVariables()
  })
  function sharedOptions(){
    if(!field?.isConnected||!field.list)return
    const list=field.list
    for(const option of list.querySelectorAll('[data-shared]'))option.remove()
    const paths=new Set([...list.options].map(o=>o.value))
    for(const path of [...inputPaths(),...sharedPaths]){
      if(paths.has(path))continue
      const option=new Option(path,path)
      option.dataset.shared=''
      list.append(option)
    }
  }
  async function usePath(path,b){
    if(field?.isConnected&&field.list&&!field.closest('[inert]')){
      const input=field
      input.value=path
      input.dispatchEvent(new Event('input',{bubbles:true}))
      dismissOverlay()
      input.focus()
      return
    }
    try{await globalThis.workspaceClipboard.writeText(path);notify('已复制 '+path)}
    catch{
      window.getSelection().selectAllChildren(b.firstChild)
      notify('已选中变量路径，按 Ctrl+C 复制')
    }
  }
  function pathButton(path,bind){
    const b=h('button','ms-var',h('span','',path),icon(bind?'plus':'copy'))
    b.dataset.varPath=path
    b.title=(bind?'填入 ':'复制 ')+path
    b.onclick=()=>usePath(path,b)
    return b
  }
  function addLinks(heading,link){
    const {path}=link
    const refs=tool('search','查看引用 · '+path,()=>links.show(link))
    const rename=tool('pen','重命名 · '+path,()=>links.rename(link))
    refs.dataset.role='variable-links'
    rename.dataset.role='variable-rename'
    refs.dataset.path=rename.dataset.path=path
    heading.append(refs,rename)
  }
  function editShared(name,remove=false){
    const expectedVersion=shared.versions[name]
    const title=!name?'新建共享变量':remove?'删除共享变量？':'修改共享变量'
    editValue(title,name?'共享.'+name:'',shared.variables[name],async(key,value)=>{
      if(name){
        if(!Object.hasOwn(shared.versions,name)||shared.versions[name]!==expectedVersion)return '变量已变化，请重新打开。'
      }else{
        if(Object.hasOwn(shared.variables,key))return '已存在同名共享变量，请直接修改。'
      }
      const params=remove?{op:'delete',name,expectedVersion}:{op:'set',name:name||key,value,expectedVersion}
      sharedVariables(await request('macro.shared',params))
    },remove)
  }
  function editPrivate(path){
    const current=snapshot
    editValue('修改调试变量',path,current.variables[path],async(_,value)=>{
      if(current!==snapshot||finished)return '调试状态已变化，请重新打开。'
      await request('macro.debug',{id:current.id,action:'set',pauseId:current.pauseId,path,value})
    })
  }
  function valueRow(path,preview,scope,bind,link){
    const heading=h('div','ms-value-head',pathButton(path,bind))
    if(link)addLinks(heading,link)
    if(scope==='shared'||!finished&&snapshot.state==='paused'){
      const name=path.slice('共享.'.length)
      const edit=tool(scope==='shared'?'code':'pen','修改 '+path,()=>scope==='shared'?editShared(name):editPrivate(path))
      edit.dataset.role=scope==='shared'?'shared-edit':'debug-edit'
      heading.append(edit)
      if(scope==='shared'){
        const remove=tool('trash','删除 '+path,()=>editShared(name,true))
        remove.dataset.role='shared-delete'
        heading.append(remove)
      }
    }
    const row=h('div','ms-value',heading,h('pre'))
    updatePreview(row,preview)
    return row
  }
  function updatePreview(row,preview){
    row.lastChild.textContent=preview
    const edit=row.querySelector('[data-role=shared-edit],[data-role=debug-edit]')
    if(!edit)return
    edit.disabled=literal(preview)===undefined
    edit.title=edit.disabled?'仅显示预览，无法直接修改':edit.ariaLabel
  }
  function sharedVariables(data){
    if(shared&&shared.version>=data.version)return
    const before=shared
    shared=data
    const entries=Object.entries(data.variables)
    const paths=[...suggestions(entries.map(([name,preview])=>({name:'共享.'+name,literal:literal(preview)})))]
    if(!before||before.truncated!==data.truncated||paths.length!==sharedPaths.length||paths.some((p,i)=>p!==sharedPaths[i])){
      sharedPaths=paths
      sharedOptions()
      refreshVariables()
    }else if(!vars.hidden){
      // A counter can change frequently. Keep focus and the scroll position.
      entries.forEach(([name,value],index)=>{
        if(value!==before.variables[name])updatePreview(live.children[index],value)
      })
    }
  }
  function debugVariables(data,done=false){
    if(snapshot===data&&finished===done)return
    snapshot=data
    finished=done
    // Finishing a run can restore the actions tab before the final snapshot.
    if(!vars.hidden||values.isConnected)renderVariables()
  }
  function refreshVariables(){
    if(!vars.hidden)renderVariables()
  }
  function renderVariables(){
    const debugging=snapshot&&!finished
    const allowed=field?.isConnected&&field.list?new Set([...field.list.options].map(o=>o.value)):null
    const groups=document.createDocumentFragment()
    const named={local:new Set(),macro:new Set(),shared:new Set(sharedPaths)}
    const roots=new Map()
    if(!debugging&&!allowed){
      for(const link of links.list()){
        const list=roots.get(link.path)??[]
        list.push(link)
        roots.set(link.path,list)
        named[link.scope].add(link.path)
      }
    }
    function appendPaths(block,paths,variables=false){
      const nested=[]
      for(const path of paths){
        if(allowed&&!allowed.has(path))continue
        if(variables&&roots.has(path)){
          const list=roots.get(path)
          for(const link of list){
            const row=h('div','ms-value-head ms-link-row',pathButton(path,false))
            const origin=link.branch||link.frameOrder||(list.length>1?'主流程':'')
            if(origin){
              row.dataset.origin=origin
              row.append(h('small','',origin))
            }
            addLinks(row,link)
            block.append(row)
          }
          continue
        }
        const b=pathButton(path,allowed)
        if(path.split('.').length>2)nested.push(b)
        else block.append(b)
      }
      if(nested.length)block.append(h('details','ms-nested',h('summary','',icon('down'),'嵌套字段 · '+nested.length),...nested))
    }
    function source(title,value){
      const block=h('div','ms-source',h('h3','',value.taskId?title+' · 任务 ID':title))
      appendPaths(block,suggestions([value]))
      if(block.children.length===1)return
      if(value.taskId&&field?.dataset.role==='task-id')groups.prepend(block)
      else groups.append(block)
    }
    function visit(list,prefix=''){
      for(const [index,step] of list.entries()){
        if(step.disabled)continue
        const order=prefix+(index+1)
        const variable=step.kind==='variable'
        const title=order+' · '+stepTitle(step)
        if(variable&&step.op!=='delete'){
          const value=output(step)
          if(value.name)for(const path of suggestions([value]))named[step.scope].add(path)
        }
        if(step.itemAs)source(title+' · 本轮',output(step,true))
        if(step.kind!=='inline')for(const {steps,suffix} of branches(step))visit(steps,order+suffix)
        if(step.saveAs)source(title,variable?{name:step.saveAs}:output(step))
      }
    }
    if(steps&&!debugging){
      if(allowed&&field.closest('[data-branch=catch]'))source('捕获异常',caughtError)
      visit(scope()?.body??steps)
    }
    const panel=document.createDocumentFragment()
    if(!debugging)panel.append(h('p','ms-hint',allowed?'点击路径填入，或手动输入「参数.名称」读取调用方传入的值。':'点击路径复制，或先选中变量输入框'))
    const section=(title,...nodes)=>h('div','ms-scope',h('h3','',title),...nodes)
    const inputs=inputPaths()
    if(inputs.length&&!debugging){
      const block=section('传入参数')
      appendPaths(block,inputs)
      if(block.childElementCount>1)panel.append(block)
    }
    const local=section('局部变量'),macro=section('宏变量'),results=section('动作结果')
    if(snapshot&&!allowed){
      const owner=snapshot.stack?.at(-1)?.name
      values.replaceChildren(h('p','ms-hint',(finished?'调试结束时的变量':'当前变量')+(owner?' · '+owner:'')),local,macro)
      for(const [path,preview] of Object.entries(snapshot.variables||{})){
        const scope=path.startsWith('局部.')?'local':path.startsWith('宏.')?'macro':null
        if(path==='参数')values.firstChild.after(section('传入参数',h('div','ms-value',h('pre','',preview))))
        else if(!scope)results.append(h('div','ms-value',h('strong','',path),h('pre','',preview)))
        else{
          const sources=roots.get(path)
          if(!sources||sources.length===1)named[scope].delete(path)
          ;(scope==='local'?local:macro).append(valueRow(path,preview,scope,false,
            sources?.length===1?sources[0]:null))
        }
      }
      if(results.childElementCount>1)values.append(results)
      if(snapshot.truncated)values.append(h('p','ms-hint','内容较长，仅显示部分变量。'))
      panel.append(values)
    }else panel.append(local,macro)
    for(const [scope,block,tip] of [['local',local,'仅在当前分支或本轮循环内有效'],['macro',macro,'本次宏运行期间有效']]){
      appendPaths(block,named[scope],true)
      if(block.childElementCount===1&&!allowed)block.append(h('p','ms-hint',debugging?'暂无变量':tip))
    }
    const add=tool('plus','新建共享变量',()=>editShared(''))
    add.dataset.role='shared-add'
    add.disabled=!shared
    const common=section('共享变量',h('p','ms-hint','所有宏可用，退出工作台后清空。'),live)
    common.firstChild.append(add)
    live.replaceChildren()
    for(const [name,preview] of Object.entries(shared?.variables||{})){
      const path='共享.'+name
      named.shared.delete(path)
      const link=!debugging&&!allowed?{path,scope:'shared',name}:null
      live.append(valueRow(path,preview,'shared',allowed,link))
    }
    if(shared?.truncated)common.append(h('p','ms-hint','内容较长，仅显示部分共享变量。'))
    appendPaths(common,named.shared,true)
    panel.append(common)
    if(groups.children.length){
      const outputs=section('可引用的动作结果',groups)
      if(allowed&&field.dataset.role==='task-id')panel.firstChild.after(outputs)
      else panel.append(outputs)
    }
    else if(!snapshot&&!allowed)panel.append(h('p','ms-hint','在动作中填写「保存结果到」，即可引用动作结果。'))
    vars.replaceChildren(panel)
  }
  return {
    catalog,pick,dismiss,insertFirst,leaveSearch,refreshVariables,debugVariables,sharedVariables,
    isolate(branch,node){
      branch.dataset.inline=node.id
      isolated.set(branch,node)
    },
    custom(items,inputs){
      parameters=inputs.map(p=>'参数.'+p.name)
      if(JSON.stringify(items)===JSON.stringify(customActions))return
      customActions=items
      catalog()
    },
    bind(list,positions){
      steps=list
      destinations=positions
      selectBranch(branch)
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
