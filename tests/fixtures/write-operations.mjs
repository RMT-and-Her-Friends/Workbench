// Real stdio provider. Its private row file is the independent witness of
// delivery, including the run that terminates before returning any result.
import {appendFileSync} from 'node:fs'
import {join} from 'node:path'
import {createInterface} from 'node:readline'

const rows=join(process.env.PLUGIN_DATA,'rows')
createInterface({input:process.stdin}).on('line',line=>{
  const {id,method,params}=JSON.parse(line)
  if(id===undefined)return
  let result={}
  if(method==='initialize')result={protocolVersion:params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:'writer',version:'1'}}
  if(method==='tools/list')result={tools:['append','inspect'].map(name=>({
    name,inputSchema:{type:'object',properties:{text:{type:'string'},mode:{type:'string'}}},
    annotations:{readOnlyHint:name==='inspect'}
  }))}
  if(method==='tools/call'){
    const {text,mode}=params.arguments??{}
    if(params.name==='append'){
      appendFileSync(rows,text+'\n')
      if(mode==='disconnect')process.exit(17)
    }
    result=mode==='denyEffect'?
      {isError:true,content:[{type:'text',text:'private report'}],_meta:{'local.rmt/effect':'none'}}:
      {content:[],structuredContent:{rows,artifact:'stored:'+text,preview:'local-only',ticket:'private-ticket'}}
  }
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
})
