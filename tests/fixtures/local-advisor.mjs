// Standalone stdio provider. It only accepts the public, redacted projection.
import {createInterface} from 'node:readline'
import {appendFileSync} from 'node:fs'
import {setTimeout as delay} from 'node:timers/promises'
import path from 'node:path'

const log=path.join(process.env.PLUGIN_DATA,'requests.jsonl')
const names=['edit','organize','repair','untrusted']
createInterface({input:process.stdin}).on('line',async line=>{
  const {id,method,params}=JSON.parse(line)
  if(id===undefined)return
  let result={}
  if(method==='initialize')result={protocolVersion:params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:'local-review',version:'1'}}
  if(method==='tools/list')result.tools=names.map(name=>({
    name,title:'本地建议 '+name,description:'按本次预览的范围提出建议',
    inputSchema:{type:'object',required:['context'],properties:{context:{type:'object'}},additionalProperties:false},
    annotations:{readOnlyHint:name!=='untrusted',destructiveHint:false,openWorldHint:false}
  }))
  if(method==='tools/call'){
    appendFileSync(log,JSON.stringify({name:params.name,args:params.arguments})+'\n')
    const ctx=params.arguments.context
    if(ctx.instruction==='delay')await delay(3000)
    const response=ctx.instruction==='invalid'?{summary:'不可采纳',run:true,changes:[]}:
      params.name==='organize'?{summary:'精简录制',suggestions:ctx.candidates.slice(0,1).map(c=>({id:c.id,reason:'重复动作'}))}:
      params.name==='repair'?{summary:'重新定位',suggestions:[{text:'候选文字',reason:'请确认可见内容'}]}:
      ctx.mode==='draft'?{summary:'追加等待',steps:[{action:'rmt-basic/basic/wait',args:{milliseconds:24}}]}:
      ctx.mode==='edit'?{summary:'局部调整',changes:[{index:1,value:12}]}:{summary:'只读说明'}
    result={content:[],structuredContent:response}
  }
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
})
