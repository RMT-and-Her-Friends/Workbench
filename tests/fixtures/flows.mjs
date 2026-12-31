// Stateless controller. The host must send back the previous state and only
// the feedback explicitly configured for that branch.
import {appendFileSync} from 'node:fs'
import {join} from 'node:path'
import {createInterface} from 'node:readline'

const trace=join(process.env.PLUGIN_DATA,'calls.jsonl')
const decide={
  name:'decide',title:'分支测试',description:'选择下一个计算步骤',
  inputSchema:{
    type:'object',additionalProperties:false,required:['scenario','_flow'],
    properties:{scenario:{type:'string'},_flow:{type:'object'}}
  }
}
function dispatch({scenario,_flow}){
  if(scenario==='expressions')return {op:'each',branch:'a',items:['1+2','3*4']}
  if(scenario==='wait')return {op:'wait',milliseconds:8000,state:'waiting'}
  if(scenario==='error')return {op:'error',message:'测试插件主动终止'}
  if(scenario==='unknown')return {op:'run',branch:'undeclared'}
  if(scenario==='pair'){
    if(_flow.state===null)return {op:'run',branch:'a',state:{index:1},value:{expr:'19 * 3'}}
    if(_flow.state?.index===1)return {op:'run',branch:'b',state:{index:2},value:{expr:'12 * 7'}}
    if(_flow.state?.index===2)return {op:'done',value:{expr:'27 + 12'}}
  }
  return {op:'error',message:'流程状态无效'}
}

createInterface({input:process.stdin}).on('line',line=>{
  const {id,method,params}=JSON.parse(line)
  if(id===undefined)return
  let result={}
  if(method==='initialize')result={
    protocolVersion:params.protocolVersion,capabilities:{tools:{}},serverInfo:{name:'probe',version:'1'}
  }
  if(method==='tools/list')result.tools=[decide,{...decide,name:'visit',title:'逐项计算'}]
  if(method==='tools/call'){
    appendFileSync(trace,JSON.stringify(params.arguments)+'\n')
    result={content:[],structuredContent:dispatch(params.arguments)}
  }
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
})
