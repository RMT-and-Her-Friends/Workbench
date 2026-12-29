import {createInterface} from 'node:readline'
import {readFileSync} from 'node:fs'

const {name,version}=JSON.parse(readFileSync(new URL('./plugin.json',import.meta.url),'utf8'))

const maxLength=16000
const inputSchema={
  type:'object',additionalProperties:false,required:['text'],
  properties:{text:{type:'string',title:'文本',minLength:1,maxLength}}
}
const tools=[
  {name:'text_stats',title:'统计文本',description:'统计总行数、字符数（不含换行符）和非空行数。'},
  {name:'unique_lines',title:'生成去重清单',description:'去除空行和行首尾空白，保留每行首次出现的顺序。'},
  {name:'duplicate_lines',title:'查找重复行',description:'忽略空行和行首尾空白，列出重复行及其出现次数。'}
].map(tool=>({...tool,inputSchema,annotations:{readOnlyHint:true,destructiveHint:false,openWorldHint:false}}))

function run(name,args){
  const text=args?.text
  if(typeof text!=='string'||!text.length||[...text].length>maxLength||Object.keys(args).length!==1)
    throw Error('请输入 1 到 '+maxLength+' 个字符。')
  const lines=text.split(/\r\n?|\n/)
  // A terminal line break ends the last line without adding another one.
  if(lines.at(-1)==='')lines.pop()
  if(name==='text_stats')return {
    lines:lines.length,characters:[...lines.join('')].length,
    nonEmptyLines:lines.filter(line=>line.trim()).length
  }
  const counts=new Map()
  for(const raw of lines){
    const line=raw.trim()
    if(line)counts.set(line,(counts.get(line)??0)+1)
  }
  if(name==='unique_lines')return {text:[...counts.keys()].join('\n')}
  return {rows:[...counts].filter(([,count])=>count>1).map(([line,count])=>({line,count}))}
}

for await(const line of createInterface({input:process.stdin})){
  let request
  try{request=JSON.parse(line)}catch{
    process.stdout.write(JSON.stringify({jsonrpc:'2.0',id:null,error:{code:-32700,message:'Parse error'}})+'\n')
    continue
  }
  const {id,method,params}=request??{}
  if(id===undefined)continue
  const reply={jsonrpc:'2.0',id}
  if(method==='initialize')reply.result={
    protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name,version}
  }
  else if(method==='ping')reply.result={}
  else if(method==='tools/list')reply.result={tools}
  else if(method==='tools/call'){
    if(!tools.some(tool=>tool.name===params?.name))reply.error={code:-32602,message:'Unknown tool'}
    else try{
      const value=run(params.name,params.arguments)
      reply.result={structuredContent:value,content:[{type:'text',text:JSON.stringify(value)}]}
    }catch(e){reply.result={isError:true,content:[{type:'text',text:e.message}]}}
  }else reply.error={code:-32601,message:'Method not found'}
  process.stdout.write(JSON.stringify(reply)+'\n')
}
