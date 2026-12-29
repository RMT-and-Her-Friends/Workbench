// A minimal, optional stdio MCP plugin. Each trigger owns its cursor, so two
// macros can observe the same file without sharing mutable server state.
import {stat} from 'node:fs/promises'
import {isAbsolute,parse} from 'node:path'
import {createInterface} from 'node:readline'

const tool={
  name:'file_updated',title:'文件新建或更新',description:'检测本机文件是否新建或更新。',
  annotations:{readOnlyHint:true,destructiveHint:false,openWorldHint:false},
  inputSchema:{type:'object',additionalProperties:false,required:['file','cursor'],properties:{
    file:{type:'string',title:'本机文件的完整路径',minLength:1},
    cursor:{type:'string'}
  }}
}
const labelTool={
  name:'file_label',title:'文件标签',description:'从文件路径生成标签文字和样式数据。',
  annotations:tool.annotations,
  inputSchema:{type:'object',additionalProperties:false,required:['file'],properties:{
    file:{type:'string',title:'文件路径',minLength:1},
    mode:{type:'string',title:'标签格式',enum:['name','stem'],default:'name'},
    size:{type:'integer',title:'字号',minimum:10,maximum:48,default:14},
    color:{type:'string',title:'文字颜色',pattern:'^#[0-9a-fA-F]{6}$',default:'#5470c6'},
    note:{type:'string',title:'备注',maxLength:500}
  }},
  outputSchema:{type:'object',properties:{text:{type:'string'},size:{type:'integer'},color:{type:'string'}}}
}
function label({file,mode='name',size=14,color='#5470c6',note=''}) {
  if(typeof file!=='string'||!file.trim()||!['name','stem'].includes(mode)||
    !Number.isInteger(size)||size<10||size>48||typeof color!=='string'||!/^#[0-9a-f]{6}$/i.test(color)||
    typeof note!=='string'||[...note].length>500)throw Error('请检查路径、标签格式、字号、颜色和备注。')
  const {name,base}=parse(file.trim())
  return {text:(mode==='stem'?name:base)+(note?'\n'+note:''),size,color}
}
async function sample({file,cursor}){
  if(typeof cursor!=='string'||typeof file!=='string'||!isAbsolute(file)||/^[\\/]{2}/.test(file))
    throw Error('请输入本机文件的完整路径。')
  let revision='missing'
  try{
    const metadata=await stat(file,{bigint:true})
    if(!metadata.isFile())throw Error()
    revision=[metadata.ino,metadata.mtimeNs,metadata.size].join('-')
  }catch(e){
    if(e.code!=='ENOENT')throw Error('无法查询文件状态，请检查路径和权限。')
  }
  // A deletion advances the cursor without firing. Re-creation fires once.
  return {cursor:revision,fired:!!cursor&&revision!=='missing'&&revision!==cursor}
}

for await(const line of createInterface({input:process.stdin})){
  const {id,method,params}=JSON.parse(line)
  if(id===undefined)continue
  const reply={jsonrpc:'2.0',id}
  if(method==='initialize')reply.result={
    protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name:'file-events',version:'1.1.0'}
  }
  else if(method==='tools/list')reply.result={tools:[tool,labelTool]}
  else if(method==='ping')reply.result={}
  else if(method==='tools/call'&&[tool.name,labelTool.name].includes(params?.name)){
    try{
      const value=params.name===tool.name?await sample(params.arguments):label(params.arguments)
      reply.result={content:[{type:'text',text:JSON.stringify(value)}],structuredContent:value}
    }catch(e){reply.result={isError:true,content:[{type:'text',text:e.message}]}}
  }else reply.error={code:-32601,message:'Method not found'}
  process.stdout.write(JSON.stringify(reply)+'\n')
}
