import {h} from '../dom.js'
import {role,notify,detail} from '../ai/controls.js'
import {request} from '../protocol.js'
import {dialog,button,branches,isLoop,stepTitle,describe} from './steps.js'
import {editAction,definitionIssue} from './action.js'
import {parseLiteral} from './fields.js'
import {exportAction,importAction,extractAction} from './action-compose.js'
import {findCalls,planEdit} from './action-links.js'

function preview(title,label,submit,...content){
  const error=h('p','ma-warning')
  const ok=button('action-confirm',label,async()=>{
    ok.disabled=true
    error.textContent=''
    d.inert=true
    try{
      const result=await submit()
      if(result===false)error.textContent='保存失败，请检查宏库并重试。'
      else if(typeof result==='string'){
        const output=h('input')
        output.readOnly=true
        output.value=result
        output.ariaLabel='动作包路径'
        output.onfocus=()=>output.select()
        d.querySelector('h2').textContent='已导出动作包'
        d.querySelector('.ma-preview').replaceChildren(h('p','','分享前请检查文件内容。'),output,
          h('div','ma-buttons',button('action-done','完成',()=>d.close())))
        d.inert=false
        output.select()
      }else d.close()
    }catch(e){error.textContent=e.message||detail(e)}
    finally{d.inert=false;ok.disabled=false}
  })
  ok.className='primary'
  const cancel=button('action-cancel','取消',()=>d.close())
  const d=dialog(title,h('div','ma-preview',...content,error,h('div','ma-buttons',cancel,ok)))
  d.oncancel=e=>{if(d.inert)e.preventDefault()}
  return ok
}

function summary(items){
  const list=h('div','ma-selection')
  for(const item of items){
    const issue=definitionIssue(item.action)
    if(issue)throw new Error(item.name+' · '+issue)
    list.append(h('div','',h('strong','',item.name),h('small','',item.steps.length+' 步')))
  }
  return list
}

function confirmImpact(plan){
  return new Promise(resolve=>{
    let accepted=false
    const list=h('div','ma-selection',...plan.locations.map(s=>h('div','',s)))
    const cancel=button('impact-cancel','返回修改',()=>d.close())
    const save=button('impact-confirm','仍然保存',()=>{accepted=true;d.close()})
    save.className='primary'
    const d=dialog('检查参数变更',h('div','ma-preview',
      h('strong','',plan.warnings.join('、')),
      h('p','','以下位置可能需要调整。已填写的值会保留，参数不匹配时调用或触发可能失败。'),
      list,h('div','ma-buttons',cancel,save)))
    d.addEventListener('close',()=>resolve(accepted),{once:true})
    cancel.focus()
  })
}

export function actionLibrary({items,uuid,pickers,select,reveal,commit,path,triggerName}){
  function references(item){
    const calls=findCalls(items(),item)
    const count=new Set(calls.map(c=>c.owner)).size
    return {count,show(){
      const list=h('div','mc-choices ma-references')
      const title=count?count+' 个宏 · '+calls.length+' 处调用':'暂时没有宏调用此动作。'
      const d=dialog('引用「'+item.name+'」的宏',h('p','',title),list)
      for(const {owner,node,order,disabled} of calls){
        const label=path(owner)
        const info='步骤 '+order+' · '+(node.mode==='async'?'异步':'同步')+(disabled?' · 已禁用':'')
        const row=button('action-reference',h('span','',label),()=>{
          d.close()
          select(owner,true)
          reveal(node)
        },'macro')
        row.append(h('small','',info))
        row.dataset.macroId=owner.id
        row.dataset.step=node.id
        row.title=label+' · '+info
        list.append(row)
      }
    }}
  }

  function configure(item){
    editAction({item,pickers,async save(action,names){
      let plan
      try{
        plan=planEdit({item,action,names,calls:findCalls(items(),item),path,triggerName})
      }catch(error){return error.message}
      if(plan.locations.length&&!await confirmImpact(plan))return false
      if(!await commit(item,plan.apply,plan.affected))return '保存失败，请检查宏库并重试。'
      if(names.size)notify('参数已更名，已同步更新相关引用。')
    }})
  }

  function exportBundle(item){
    try{
      const data=exportAction({item,items:items()})
      const list=summary(data.items)
      preview('导出自定义动作','导出',async()=>{
        const {path}=await request('macro.exportAction',data)
        return path
      },list,h('p','','包含所引用的宏、步骤、参数和预设。分享前请检查是否含有隐私信息。触发器、授权和插件本体不随包导出。'))
    }catch(e){notify(e.message||detail(e))}
  }

  const file=role('macro-bundle')
  role('macro-import').onclick=()=>file.click()
  file.onchange=async()=>{
    const source=file.files[0]
    file.value=''
    if(!source)return
    try{
      const {value:data,error}=parseLiteral((await source.text()).replace(/^\uFEFF/,''),'json')
      if(error)throw new Error('无法读取动作包。'+error)
      const {action,items:added}=importAction({data,items:items(),uuid})
      const list=summary(added)
      preview('导入自定义动作','导入',async()=>{
        if(!await commit(action,()=>{
          const start=items().push(...added)-added.length
          return ()=>items().splice(start,added.length)
        }))return false
        select(action,true)
        return true
      },list,h('p','','将作为新宏添加到宏库，不覆盖已有内容。不会导入触发器或自动运行。请在运行前检查步骤及所需插件。'))
    }catch(e){notify(e.message||detail(e))}
  }

  function extract(item,selection){
    const name=h('input'),choices=h('div','ma-selection'),hint=h('p')
    const targets=new Map(items().map(m=>[m.id,m.name]))
    name.dataset.role='action-title'
    name.ariaLabel='动作名称'
    const names=new Set(items().filter(m=>m.parent===item.parent).map(m=>m.name))
    name.value='新建动作'
    for(let i=2;names.has(name.value);i++)name.value='新建动作 '+i
    let plan
    const rows=[]
    function update(){
      plan=null
      ok.disabled=true
      for(const row of rows)row.box.checked=selection?.list===row.list&&row.index>=selection.start&&row.index<=selection.end
      hint.className=''
      if(!selection){hint.textContent='选择同一分支的起止步骤，将自动选中中间步骤。';return}
      try{
        const {list,start,end}=selection
        plan=extractAction({item,list,start,count:end-start+1,name:name.value,uuid,isLoop})
        const {inputs,output}=plan.action.action
        hint.textContent=['将 '+(end-start+1)+' 步替换为一次调用',inputs.length?'传入 '+inputs.map(p=>p.name).join('、'):'',output?'返回 '+output:''].filter(Boolean).join(' · ')
        ok.disabled=false
      }catch(e){hint.className='ma-warning';hint.textContent=e.message}
    }
    function visit(list,prefix=''){
      list.forEach((node,index)=>{
        const order=prefix+(index+1)
        const box=h('input')
        box.type='checkbox'
        box.dataset.step=node.id
        rows.push({box,list,index})
        box.onchange=()=>{
          if(!box.checked){
            if(selection.start===selection.end)selection=null
            else if(index===selection.start)selection.start++
            else selection.end=index-1
          }else if(selection?.list===list){
            selection.start=Math.min(index,selection.start)
            selection.end=Math.max(index,selection.end)
          }else selection={list,start:index,end:index}
          update()
        }
        const text=h('span','',stepTitle(node),node.disabled?'（已停用）':'')
        const info=describe(node,targets)
        if(info)text.append(h('small','','　'+info))
        text.title=text.textContent
        choices.append(h('label','',box,h('small','',order),text))
        for(const b of branches(node))visit(b.steps,order+b.suffix+'.')
      })
    }
    visit(item.steps)
    const ok=preview('封装步骤','封装',async()=>{
      const {action,call}=plan
      const {list,start,end}=selection
      if(!await commit(item,()=>{
        const original=list.splice(start,end-start+1,call)
        items().push(action)
        return ()=>{items().splice(items().indexOf(action),1);list.splice(start,1,...original)}
      },[],action))return false
      reveal(call)
      notify('已创建「'+action.name+'」，可在宏库中编辑。')
      return true
    },name,choices,hint)
    name.oninput=update
    update()
    name.select()
  }
  return {configure,extract,exportBundle,references}
}
