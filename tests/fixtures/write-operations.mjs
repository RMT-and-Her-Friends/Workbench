// Real stdio provider. Its private row file is the independent witness of
// delivery, including the run that terminates before returning any result.
import {appendFileSync} from 'node:fs'
import {join} from 'node:path'
import {createInterface} from 'node:readline'

const rows=join(process.env.PLUGIN_DATA,'rows')
const partial=process.env.WRITER_APPEND_JSONL==='partial'
const jsonl=partial||process.env.WRITER_APPEND_JSONL==='1'
createInterface({input:process.stdin}).on('line',line=>{
  const {id,method,params}=JSON.parse(line)
  if(id===undefined)return
  let result={}
  if(method==='initialize')result={protocolVersion:params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:'writer',version:'1'}}
  if(method==='tools/list')result={tools:['append','inspect'].map(name=>jsonl&&name==='append'?{
    name,inputSchema:{type:'object',properties:{text:{type:'string'}},required:['text']},
    annotations:{readOnlyHint:false},_meta:{'local.rmt/append':'jsonl-v1'}
  }:{
    name,inputSchema:{type:'object',properties:{text:{type:'string'},mode:{type:'string'}}},
    annotations:{readOnlyHint:name==='inspect'}
  })}
  if(method==='tools/call'){
    const {text,mode}=params.arguments??{}
    if(params.name==='append'){
      if(jsonl){
        const {id,number,nonce}=params._meta?.['local.rmt/append']??{}
        if(!id||!Number.isInteger(number)||!nonce||typeof text!=='string')process.exit(18)
        const line=Buffer.from(JSON.stringify({id,number,nonce,text})+'\n')
        appendFileSync(join(process.env.PLUGIN_DATA,'records.jsonl'),partial?line.subarray(0,-5):line)
        process.exit(17)
      }
      appendFileSync(rows,text+'\n')
      if(mode==='disconnect')process.exit(17)
    }
    result=mode==='denyEffect'?
      {isError:true,content:[{type:'text',text:'private report'}],_meta:{'local.rmt/effect':'none'}}:
      {content:[],structuredContent:{rows,artifact:'stored:'+text,preview:'local-only',ticket:'private-ticket'}}
  }
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
})
