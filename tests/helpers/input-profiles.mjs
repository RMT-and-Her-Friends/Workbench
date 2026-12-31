// 只通过公开 MCP 读取目录，不调用工具，不加载驱动。
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtemp,writeFile,rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'

const binary=path.resolve(process.env.CARGO_TARGET_DIR??'target','debug','rmt-input.exe')
const home=await mkdtemp(path.join(tmpdir(),'rmt-input-profiles-'))
async function catalog(settings){
  const file=path.join(home,'rmt-input.json')
  await writeFile(file,JSON.stringify(settings))
  const service=spawn(binary,[],{cwd:home,windowsHide:true,timeout:12000,
    env:{SystemRoot:process.env.SystemRoot,TEMP:home,TMP:home,RMT_INPUT_CONFIG:file},stdio:['pipe','pipe','inherit']})
  const closed=once(service,'close')
  const lines=createInterface({input:service.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]()
  function send(id,method,params){
    service.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n')
  }
  async function read(id){
    for(;;){
      const {done,value}=await lines.next()
      assert.ok(!done,'输入提供方在答复前退出')
      const frame=JSON.parse(value)
      if(frame.method?.startsWith('notifications/'))continue
      assert.equal(frame.id,id)
      assert.ok(!frame.error,JSON.stringify(frame.error))
      return frame.result
    }
  }
  try{
    send(1,'initialize',{protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'device-review',version:'1.0.0'}})
    assert.equal((await read(1)).serverInfo.name,'rmt-input')
    send(undefined,'notifications/initialized')
    send(2,'tools/list',{})
    const {tools}=await read(2)
    return Object.fromEntries(tools.map(t=>[t.name,t.inputSchema.properties]))
  }finally{
    service.stdin.end()
    assert.equal((await closed)[0],0)
  }
}
try{
  const old=await catalog({ahi:{keyboard:1,mouse:11}})
  assert.equal(old.press_key.ahi_profile,undefined)
  assert.ok(old.press_key.backend.enum.includes('ahi'))
  const mixed=await catalog({ahi:{keyboard:1,mouse:11},ahi_devices:[{keyboard:2},{mouse:13},{keyboard:4,mouse:14}],viiper:true})
  assert.deepEqual(mixed.press_key.ahi_profile.enum,['K2-M0','K4-M14'])
  assert.deepEqual(mixed.drag_mouse.ahi_profile.enum,['K0-M13','K4-M14'])
  assert.deepEqual(mixed.input_sequence.ahi_profile.enum,['K2-M0','K0-M13','K4-M14'])
  assert.ok(mixed.key_chord.backend.enum.includes('viiper'))
  for(const name of ['type_text','input_track','screen_mouse','screen_track'])assert.equal(mixed[name].ahi_profile,undefined)
  const removed=await catalog({viiper:true})
  assert.equal(removed.press_key.ahi_profile,undefined)
  assert.ok(!removed.press_key.backend.enum.includes('ahi'))
  console.log('通过：独立客户端核对旧输入设置、分动作设备组合、后端和移除后的目录')
}finally{
  await rm(home,{recursive:true,force:true,maxRetries:5})
}
