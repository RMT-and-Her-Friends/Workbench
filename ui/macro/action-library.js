import {h} from '../dom.js'
import {role,notify,detail} from '../ai/controls.js'
import {request} from '../protocol.js'
import {dialog,button,branches,isLoop,stepTitle,describe} from './steps.js'
import {editAction,definitionIssue} from './action.js'
import {parseLiteral} from './fields.js'
import {exportAction,importAction,extractAction} from './action-compose.js'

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

export function actionLibrary({items,uuid,pickers,select,reveal,commit}){
  function references(item){
    const calls=list=>list.some(n=>n.kind==='call'&&n.macroId===item.id||branches(n).some(b=>calls(b.steps)))
    return items().filter(m=>m!==item&&m.kind==='macro'&&calls(m.steps)).length
  }

  function configure(item){
    editAction({item,pickers,save:action=>commit(item,()=>{
      const previous=item.action
      item.action=action
      return ()=>{item.action=previous}
    })})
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

  function extract(item){
    const name=h('input'),choices=h('div','ma-selection'),hint=h('p')
    const targets=new Map(items().map(m=>[m.id,m.name]))
    name.dataset.role='action-title'
    name.ariaLabel='动作名称'
    const names=new Set(items().filter(m=>m.parent===item.parent).map(m=>m.name))
    name.value='新建动作'
    for(let i=2;names.has(name.value);i++)name.value='新建动作 '+i
    let selection,plan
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
      }))return false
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
