// Exercise the shipped shell, ordered chat service and loopback request bodies.
import {aiFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'
import {mkdir,readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {isolated,model,role,element,reply,turns} from './scope-window.mjs'

const composer=element(role('composer'))+'.value'
const prompt=element('.ai-review[open]')
const complete=element(role('stop'))+'.hidden'
const protocol=(ui,method,params)=>ui("import('./protocol.js').then(({request})=>request("+
  JSON.stringify(method)+','+JSON.stringify(params)+").then(value=>({value}),e=>({error:e.detail||e.code})))")
async function consent({start,service,ui,click,configure,send,received,wait,shot}){
  const a=await service(n=>reply(n===3?'切换后回复2':'初始回复'+n)), b=await service(n=>reply('切换后回复'+n))
  await start()
  await configure(a)
  await send('来自甲的记录')
  await received('初始回复1')
  await configure(a,'另一个模型')
  await send('只换模型')
  await received('初始回复2')
  assert.equal(a.requests[1].model,'另一个模型')
  await configure(b)
  await send('保留草稿')
  await wait(prompt+'?.innerText.includes("带历史继续")')
  assert.equal(b.requests.length,0)
  assert.ok((await ui(prompt+'.innerText')).includes(b.url))
  await shot('history-confirm')
  await ui(prompt+'.querySelector("footer button").click();true')
  await wait('!'+prompt)
  assert.equal(await ui(composer),'保留草稿')
  assert.equal(b.requests.length,0)
  await click('send')
  await click('include')
  await received('切换后回复1')
  assert.deepEqual(turns(b.requests[0]),[['user','来自甲的记录'],['assistant','初始回复1'],
    ['user','只换模型'],['assistant','初始回复2'],['user','保留草稿']])
  await start()
  await click('chat-item')
  await received('切换后回复1')
  await send('重启后继续')
  await received('切换后回复2')
  assert.equal(turns(b.requests[1]).length,7)
  await configure(a)
  await click('retry')
  await wait(prompt+'?.innerText.includes("重新生成")')
  assert.equal(a.requests.length,2)
  await click('include')
  await wait('!'+prompt+' && '+complete)
  await wait(element(role('send'))+'.hidden===false && !'+element(role('delete-chat'))+'.disabled')
  assert.deepEqual(turns(a.requests[2]),turns(b.requests[1]))
  await wait(complete)
  await send('重新生成后的追问')
  await received('初始回复4')
  assert.deepEqual(turns(a.requests[3]).at(-2),['assistant','切换后回复2'])
  console.log('PASS same-service model change, cancel keeps draft, explicit history, restart, switch back and retry')
}

async function credentials({start,home,service,ui,configure,send,received,wait,click}){
  const a=await service(n=>reply('凭据回复'+n))
  await start()
  await configure(a,model,'fixture-key-one')
  await send('验证连接')
  await received('凭据回复1')
  await configure(a,model,'fixture-key-two')
  await send('更换账号')
  await wait(prompt+'?.open')
  assert.equal(a.requests.length,1)
  assert.doesNotMatch(await ui(prompt+'.innerText'),/fixture-key/)
  await click('include')
  await received('凭据回复2')
  await start()
  await click('chat-item')
  await received('凭据回复2')
  await send('相同账号')
  await received('凭据回复3')
  await wait(complete)
  const {value:{chats}}=await protocol(ui,'ai.history')
  const stored=await readFile(aiFile(home,'chats',chats[0].id+'.json'),'utf8')
  assert.doesNotMatch(stored,/fixture-key/)
  assert.doesNotMatch(JSON.stringify(chats),/fixture-key|_host|recipient|messages/)
  console.log('PASS key rotation requires confirmation, stable after restart, no keys in chat or sidebar')
}

async function legacy({start,home,service,ui,configure,send,received,wait,click,shot}){
  const id=randomUUID(), dir=path.join(home,'ai/chats')
  await mkdir(dir,{recursive:true})
  const messages=[{role:'user',content:'更早的私有历史'},{role:'assistant',content:'旧回复',model,status:'done'},
    {role:'user',content:'原始问题'},{role:'assistant',content:'中断内容',model,status:'error',steps:[
      {seq:1,round:1,name:'calculate',state:'success',input:'不可外发的参数',output:'合计 18'}]}]
  await writeFile(path.join(dir,id+'.json'),JSON.stringify({id,title:'旧会话',created:1,updated:1,messages}))
  const b=await service(n=>reply('整理完毕'+n))
  await start()
  await configure(b)
  await click('chat-item')
  await received('旧回复')
  await click('recover-tools')
  await click('summarize-tools')
  await wait(prompt+'?.innerText.includes("仅发送以下内容")')
  assert.equal(b.requests.length,0)
  const reviewed=await ui(prompt+'.querySelector("pre").textContent')
  assert.match(reviewed,/原始问题[\s\S]*calculate.*合计 18/)
  assert.doesNotMatch(reviewed,/更早|旧回复|中断内容|不可外发的参数/)
  await shot('summary-confirm')
  await click('include')
  await received('整理完毕1')
  assert.equal(b.requests[0].tools,undefined)
  assert.deepEqual(turns(b.requests[0]),[['user',reviewed]])
  await wait('document.querySelector(".interrupted-answer")?.textContent.includes("中断内容")')
  await start()
  await click('chat-item')
  await received('整理完毕1')
  assert.match(await ui('document.querySelector(".interrupted-answer").textContent'),/中断内容/)
  const saved=JSON.parse(await readFile(aiFile(home,'chats',id+'.json'),'utf8'))
  assert.equal(saved.messages.length,4)
  assert.equal(saved.messages.at(-1).interrupted.content,'中断内容')
  assert.equal(saved.messages.at(-1).interrupted.steps,undefined)
  await send('后续单独提问')
  await wait(prompt+'?.innerText.includes("只发新问题")')
  assert.equal(b.requests.length,1)
  await click('fresh')
  await received('整理完毕2')
  assert.deepEqual(turns(b.requests[1]),[['user','后续单独提问']])
  assert.equal((await protocol(ui,'ai.history')).value.chats.length,2)
  console.log('PASS legacy history readable, limited summary sends exactly reviewed text without tools or future grant')
}

async function conflicts({start,home,service,ui,configure,send,received,wait}){
  const a=await service(()=>reply('已存内容')),b=await service(()=>reply('不应收到'))
  await start()
  await configure(a)
  await send('私有历史')
  await received('已存内容')
  await wait(complete)
  await configure(b)
  const rpc=(method,params)=>protocol(ui,method,params)
  const {value:{chats:[{id,revision}]}}=await rpc('ai.history')
  const turn={id:randomUUID(),chatId:id,forkId:randomUUID(),revision,base:b.url,model,updated:Date.now(),
    kind:'ask',content:'未发送草稿',tools:[]}
  const prepare=async()=>{
    const {value,error}=await rpc('ai.prepare',turn)
    assert.ok(value?.preview,error)
    return {...turn,ticket:value.ticket,decision:'include'}
  }
  const refused=async params=>assert.ok((await rpc('ai.generate',params)).error)
  await refused({...turn,messages:[{role:'user',content:'旧协议'}]})
  for(const patch of [{content:'改动内容'},{tools:['read_file']},{decision:'send'}]){
    const original=await prepare()
    await refused({...original,...patch})
    await refused(original)
  }
  const stale=await prepare()
  await rpc('ai.configure',{base:a.url,model})
  await rpc('ai.configure',{base:b.url,model})
  await refused(stale)
  const preview=await prepare()
  const file=aiFile(home,'chats',id+'.json')
  const data=JSON.parse(await readFile(file,'utf8'))
  data.title='其他窗口保存'
  await writeFile(file,JSON.stringify(data))
  await refused(preview)
  await send(turn.content)
  await wait('document.querySelector(".toast")?.textContent.includes("重新核对")')
  assert.equal(await ui(composer),turn.content)
  assert.equal(b.requests.length,0)
  assert.equal(a.requests.length,1)
  assert.equal(JSON.parse(await readFile(file,'utf8')).title,data.title)
  console.log('PASS old messages protocol, altered input/tools, replay, connection change and stale disk revision send zero requests')
}
for(const test of [consent,credentials,legacy,conflicts]){
  try{await isolated(test)}catch(error){console.error('FAIL',test.name,error);process.exitCode=1}
}
