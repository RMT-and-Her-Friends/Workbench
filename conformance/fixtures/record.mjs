import {appendFileSync,existsSync} from 'node:fs'
import {setTimeout as sleep} from 'node:timers/promises'
import {join} from 'node:path'
import {createInterface} from 'node:readline'

function tool(name,field){
  return {name,title:name,description:name,
    annotations:{readOnlyHint:true,destructiveHint:false,openWorldHint:false},
    inputSchema:{type:'object',required:[field],properties:{[field]:{type:field==='context'?'object':'string'}},additionalProperties:false}}
}
let delayed=false
createInterface({input:process.stdin}).on('line',async line=>{
  const {id,method,params}=JSON.parse(line)
  if(id===undefined)return
  let result={}
  if(method==='initialize')result={
    protocolVersion:params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:'probe',version:'1'}
  }
  if(method==='tools/list')result.tools=[tool('observe','cursor'),tool('apply','id'),tool('review','context')]
  if(method==='tools/call'){
    appendFileSync(join(process.env.PLUGIN_DATA,'calls.jsonl'),JSON.stringify(params)+'\n')
    if(params.name==='review'){
      const choices=params.arguments.context.candidates
      result={content:[],structuredContent:{summary:'整理重复输入',suggestions:choices.slice(0,1).map(c=>({id:c.id,reason:'插件建议'}))}}
    }else{
      const cursor=params.arguments.cursor
      result={content:[],structuredContent:{cursor:cursor?'2':'1',
        events:[{action:'apply',args:{id:cursor?'new':'old'}}]}}
      if(cursor==='2'&&!delayed){
        delayed=true
        // Finish a pre-blur request only after the fixture regains focus.
        const release=join(process.env.PLUGIN_DATA,'release')
        for(let i=0;i<300&&!existsSync(release);i++)await sleep(30)
        result.structuredContent={cursor:'late',events:[{action:'apply',args:{id:'stale'}}]}
      }
    }
  }
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
})
