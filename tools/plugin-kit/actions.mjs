// Compare declarations, never the user's installed tools, macro arguments or grants.
import {isDeepStrictEqual} from 'node:util'

const audiences=['interactive','automation','recording','monitor','view']
const labels={interactive:'交互',automation:'自动化',recording:'录制',monitor:'监测',view:'视图'}
const record=x=>x!==null&&typeof x==='object'&&!Array.isArray(x)
const valid=x=>typeof x==='string'&&x.length>0&&x===x.trim()&&!/[\x00-\x1f\x7f]/.test(x)

function validateSchema(schema,field,key){
  const fields=schema?.properties,required=schema?.required??[]
  if(schema?.type!=='object'||!record(fields)||!Object.values(fields).every(record)||
    !Array.isArray(required)||!required.every(k=>typeof k==='string'&&Object.hasOwn(fields,k)))
    throw Error(key+' · 请核对 '+field+' 的对象字段与必填项')
}
export function actionDetails(ext,key,action){
  const contract=action.actionContract
  if(!valid(contract?.publisher)||!valid(contract.id)||!Number.isSafeInteger(contract.major)||contract.major<1)
    throw Error(key+' · 请核对 actionContract 的 publisher、id 和正整数 major')
  const tool=ext.contributes?.tools?.find(t=>key==='local/'+t.name)
  if(!tool)throw Error(key+' · 请声明对应的 local 工具')
  validateSchema(tool.inputSchema,'inputSchema',key)
  if(tool.outputSchema!==undefined)validateSchema(tool.outputSchema,'outputSchema',key)
  const fields=tool.inputSchema.properties,order=action.fieldOrder??[]
  if(!Array.isArray(order)||!order.every(k=>typeof k==='string'&&Object.hasOwn(fields,k))||new Set(order).size!==order.length)
    throw Error(key+' · fieldOrder 只能排列已声明的字段，不能重复')
  const scope=ext.toolAudiences&&Object.hasOwn(ext.toolAudiences,key)?ext.toolAudiences[key]:audiences
  if(!Array.isArray(scope)||!scope.includes('automation')||!scope.every(s=>audiences.includes(s))||new Set(scope).size!==scope.length)
    throw Error(key+' · 请核对 toolAudiences 并允许 automation 用途')
  return {tool,contract,scope}
}

function single(doc){
  const ext=doc.extensions['local.rmt.workbench']
  const actions=Object.entries(ext.toolMetadata?.['local.rmt.actions.v1']??{}).filter(([,a])=>a.macro===true)
  if(actions.length!==1)throw Error('每个工程须提供一个有契约声明的宏动作')
  const [key,action]=actions[0]
  const {tool,contract,scope}=actionDetails(ext,key,action)
  return {
    provider:doc.name+' '+doc.version+' · '+key,
    contract:{publisher:contract.publisher,id:contract.id,major:contract.major},
    semantics:tool.description||'未声明',
    inputs:tool.inputSchema,outputs:tool.outputSchema??'未声明',
    audiences:audiences.filter(s=>scope.includes(s)).map(s=>labels[s]).join('、'),hints:tool.annotations??{}
  }
}

function fields(schema){
  if(!record(schema))return '未声明'
  const {properties,required=[],type,additionalProperties,...extra}=schema
  const parts=Object.entries(properties).map(([key,s])=>{
    const {type,title,minLength,maxLength,...rules}=s
    const terms=[type,Array.isArray(required)&&required.includes(key)?'必填':'可选']
    if(minLength!==undefined)terms.push('最短 '+minLength)
    if(maxLength!==undefined)terms.push('最长 '+maxLength)
    if(Object.hasOwn(rules,'default')){
      terms.push('默认 '+JSON.stringify(rules.default))
      delete rules.default
    }
    if(Object.keys(rules).length)terms.push(JSON.stringify(rules))
    return (title?title+' '+key:key)+'（'+terms.join('，')+'）'
  })
  if(additionalProperties===false)parts.push('不接受额外字段')
  else if(additionalProperties!==undefined)parts.push('额外字段 '+JSON.stringify(additionalProperties))
  if(Object.keys(extra).length)parts.push(JSON.stringify(extra))
  return parts.join('、').replace(/[\x00-\x1f\x7f]/g,' ')
}

function describe(key,value){
  if(key==='contract')return value.publisher+' / '+value.id+' v'+value.major
  if(key==='inputs'||key==='outputs')return fields(value)
  if(key==='hints'&&Object.keys(value).length===3&&value.readOnlyHint===true&&value.destructiveHint===false&&value.openWorldHint===false)
    return '只读、本地、非破坏性'
  return typeof value==='string'?value.replace(/[\x00-\x1f\x7f]/g,' '):JSON.stringify(value)
}

export function compareActions(before,after){
  const left=single(before),right=single(after)
  const names={provider:'实现与版本',contract:'动作契约',semantics:'语义',inputs:'参数',outputs:'输出',audiences:'可用范围',hints:'效果声明'}
  const changes=Object.keys(names).filter(k=>!isDeepStrictEqual(left[k],right[k]))
  const sameContract=!changes.includes('contract')
  const lines=Object.entries(names).map(([k,label])=>label+'　'+describe(k,left[k])+
    (changes.includes(k)?' → '+describe(k,right[k]):'（相同）'))
  lines.push(sameContract?'契约标识相同。请在宏中核对实际参数和目标后确认切换。':'契约不匹配，不能直接替换。')
  lines.push('授权　用途和效果仅为声明。原授权不随切换转移，新实现的启用、宏和视图调用须分别核对。')
  return {sameContract,changes,lines}
}
