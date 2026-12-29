import {branches} from './action-links.js'
import {terms,unary,draftKey} from './predicate.js'

// Folding only ASCII letters keeps offsets in the original UTF-16 string,
// including after characters such as İ whose Unicode lowercase expands.
const fold=text=>text.replace(/[A-Z]/g,c=>c.toLowerCase())
const has=(object,key)=>object!=null&&Object.hasOwn(object,key)
const constraints=new WeakMap()
const names=new Map(Object.entries({
  text:'文本',path:'文件路径',template_path:'模板图片',template_paths:'模板图片列表',
  window_id:'窗口标题',name:'控件名称',automation_id:'控件 ID',control_type:'控件类型',
  parent_id:'父控件 ID',parent_name:'父控件名称',color:'颜色',key:'按键',content:'内容',
}))

function property(rule,key){
  return has(rule?.properties,key)?rule.properties[key]:rule?.additionalProperties
}

function toolRule(owner,key,rule){
  if(owner.type==='text'&&key==='text')return {nonblank:true}
  if(owner.type==='color'&&key==='color')return {color:true}
  if(owner.type==='image'&&key==='template_path')return {image:true}
  if(owner.plugin==='rmt-vision'&&key==='template_paths')return {...rule,items:{...rule?.items,image:true}}
  if(['rmt-vision','rmt-ocr'].includes(owner.plugin)&&['template_path','path'].includes(key))return {...rule,image:true}
  if((owner.type==='control'||owner.plugin==='rmt-uia')&&['name','automation_id'].includes(key)){
    const other=owner.args[key==='name'?'automation_id':'name']
    if(!other||typeof other==='string'&&!other.trim())return {...rule,nonblank:true}
  }
  return rule
}

function inputRule(input){
  if(input?.type==='choice')return {enum:input.options}
  if(input?.type==='file'||input?.type==='text'&&input.required)return {nonblank:true}
}

export function replacementRows(items,query,{schema=()=>undefined,selected,action}={}){
  if(!query)return []
  const term=fold(query),rows=[]
  const actions=new Map(items.map(item=>[item.id,item.action]))
  function fields(item,node,order,disabled,base){
    function literal(value,path,label,rule,bindings=true){
      if(has(rule,'const')||rule?.readOnly===true)return
      if(typeof value==='string'){
        const text=fold(value),matches=[]
        for(let start=text.indexOf(term);start!==-1;start=text.indexOf(term,start+term.length)){
          matches.push({start,end:start+term.length})
        }
        if(!matches.length)return
        const row={item,node,order,disabled,label,path:[...base,...path],before:value,matches}
        if(rule)constraints.set(row,rule)
        rows.push(row)
      }else if(Array.isArray(value)){
        value.forEach((part,i)=>literal(part,[...path,i],label+'['+i+']',
          rule?.prefixItems?.[i]??rule?.items,bindings))
      }else if(value&&typeof value==='object'){
        const keys=Object.keys(value)
        if(bindings&&keys.length===1&&keys[0]==='$var')return
        for(const key of keys){
          const window=keys.length===1&&key==='$window'
          literal(value[key],[...path,key],window?label:label+'.'+key,
            window?{...property(rule,key),nonblank:true}:property(rule,key),bindings)
        }
      }
    }
    function parameters(owner,path,prefix){
      const call=owner.kind==='call'||owner.kind==='inline'
      const locator=path[0]==='locators'
      if(call&&owner.drafts?.call)return
      const drafts=call?owner.drafts?.action:owner.drafts
      let shape,inputs
      if(call){
        const target=owner.kind==='inline'?owner.action:action?.(owner.macroId)??actions.get(owner.macroId)
        inputs=target?.inputs
      }else if(!locator)shape=schema(owner)
      else if(owner.type==='plugin')shape=schema({...owner,kind:'tool'})
      // A free-form tool has one editor for the entire arguments object.
      if(!call&&has(drafts,'')&&!has(shape?.properties,''))return
      for(const [key,value] of Object.entries(owner.args??{})){
        if(has(drafts,key))continue
        const rule=call?inputRule(inputs?.find(input=>input.name===key)):toolRule(owner,key,property(shape,key))
        const label=prefix+(rule?.title||(call?key:names.get(key)??key))
        literal(value,[...path,'args',key],label,rule,!locator)
      }
    }
    function field(key,label,nonblank=false){
      if(!has(node.drafts,key))literal(node[key],[key],label,nonblank?{nonblank}:undefined)
    }
    const comment=node.kind==='comment'
    if(node.kind==='group')field('title','分组名称',true)
    if(node.note)literal(node.note,['note'],comment?'注释':'备注',{nonblank:comment})
    switch(node.kind){
      case 'tool':case 'flow':
        parameters(node,[],'')
        if(node.probe)parameters(node.probe,['probe'],'检测动作 · ')
        break
      case 'call':case 'inline':parameters(node,[],'调用参数 · ');break
      case 'target':
        field('windowTitle','窗口标题',true)
        node.locators.forEach((locator,i)=>parameters(locator,['locators',i],'定位 '+(i+1)+' · '))
        break
      case 'if':case 'while':
        terms(node).forEach((term,i)=>{
          if(!unary(term)&&!has(node.drafts,draftKey(i)))
            literal(term.right,i?['extra',i-1,'right']:['right'],i?'比较值 '+(i+1):'比较值')
        })
        break
      case 'task':field('taskId','任务 ID',true);break
      case 'return':field('value','返回值');break
      case 'variable':
        if(node.op==='compareSet')field('expected','期望值')
        if(!['read','delete'].includes(node.op))field('value','变量值')
    }
  }
  function visit(item,steps,path,prefix,disabled,include){
    steps.forEach((node,index)=>{
      const base=[...path,index],order=prefix+(index+1)
      const inactive=disabled||!!node.disabled,inside=include||selected.has(node)
      if(inside)fields(item,node,order,inactive,base)
      Object.entries(branches(node)).forEach(([key,children],i)=>{
        const suffix=i<26?String.fromCharCode(65+i):(i+1)+'.'
        const branch=node.kind==='flow'?[...base,'branches',key]:[...base,key]
        visit(item,children,branch,order+'.'+suffix,inactive,inside)
      })
    })
  }
  for(const item of items)if(item.kind==='macro')visit(item,item.steps,['steps'],'',false,!selected)
  return rows
}

export function replacedText(row,replacement,chosen=row.matches){
  let result='',offset=0
  for(const {start,end} of chosen){
    result+=row.before.slice(offset,start)+replacement
    offset=end
  }
  result+=row.before.slice(offset)
  const rule=constraints.get(row)
  if(!rule||result===row.before)return result
  const fail=message=>{throw new Error(row.label+' · '+message)}
  if(rule.nonblank&&!result.trim())fail('不能为空')
  if(Array.isArray(rule.enum)&&!rule.enum.includes(result))fail('请使用有效选项')
  if(rule.minLength!=null||rule.maxLength!=null){
    const length=[...result].length
    if(length<rule.minLength)fail('至少需要 '+rule.minLength+' 个字符')
    if(length>rule.maxLength)fail('最多允许 '+rule.maxLength+' 个字符')
  }
  if(rule.color&&!/^#[\da-f]{6}$/i.test(result))fail('请填写颜色，例如 #3366FF')
  if(rule.image&&!/^(?:[a-z]:[\\/]|\\\\|\/)/i.test(result))fail('请填写图片的绝对路径')
  return result
}
