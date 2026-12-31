import test from 'node:test'
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {readFileSync} from 'node:fs'
import {fileURLToPath} from 'node:url'

const root=new URL('../../packs/examples/text-utils/',import.meta.url)
const read=name=>JSON.parse(readFileSync(new URL(name,root),'utf8'))
const manifest=read('plugin.json')
const server=read('mcp.json').mcpServers.local
const call=(name,text)=>({method:'tools/call',params:{name,arguments:{text}}})

function session(...requests){
  const messages=[
    {id:0,method:'initialize',params:{protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'test',version:'1'}}},
    {method:'notifications/initialized'},
    ...requests.map((request,index)=>({id:index+1,...request}))
  ]
  const input=messages.map(message=>JSON.stringify({jsonrpc:'2.0',...message})).join('\n')+'\n'
  const script=server.args[0].replace('${PLUGIN_ROOT}/','')
  const child=spawnSync(process.execPath,[fileURLToPath(new URL(script,root))],{input,encoding:'utf8',timeout:5000})
  assert.equal(child.status,0,child.error?.message??child.stderr)
  const replies=child.stdout.trim().split('\n').map(line=>JSON.parse(line))
  assert.deepEqual(replies.map(r=>r.id),[0,...requests.map((_,i)=>i+1)])
  assert.deepEqual(replies[0].result.serverInfo,{name:manifest.name,version:manifest.version})
  return replies.slice(1)
}

test('text-utils links its own three views to local read-only MCP tools without macro declarations',()=>{
  const {views,requires,tools}=manifest.extensions['local.rmt.workbench']
  assert.deepEqual(requires.capabilities,['ui.pages','ui.sidebars','ui.panels','ui.toolActions'])
  assert.equal(tools,undefined)
  assert.equal(server.command,'node')
  assert.equal(views.overview.target,'workbench.page')
  assert.equal(views.quick.target,'workbench.sidebar')
  assert.equal(views.clean.target,'workbench.panel')
  assert.equal(views.overview.blocks[0].tool,'local/text_stats')
  const [{result}]=session({method:'tools/list'})
  const blocks=Object.values(views).flatMap(view=>view.blocks)
  for(const block of blocks.filter(b=>b.type==='open'))assert.ok(Object.hasOwn(views,block.view))
  assert.deepEqual([...new Set(blocks.filter(b=>b.type==='tool').map(b=>b.tool))].sort(),result.tools.map(t=>'local/'+t.name).sort())
  for(const tool of result.tools){
    assert.equal(tool.annotations.readOnlyHint,true)
    assert.equal(tool.annotations.openWorldHint,false)
    assert.deepEqual(tool.inputSchema.required,['text'])
    assert.equal(tool.inputSchema.properties.text.type,'string')
  }
})

test('mixed line endings, Unicode code points and repeated rows use stable first-seen order',()=>{
  const text=' 乙 \r\n甲\n乙\r \r\n甲\n乙\na\nA\n'
  const replies=session(call('text_stats','兔🐇\r\n \nA\r'),call('unique_lines',text),
    call('duplicate_lines',text),call('duplicate_lines','a\nb'),call('unique_lines','\n \n'))
  const values=replies.map(r=>r.result.structuredContent)
  assert.deepEqual(values,[{lines:3,characters:4,nonEmptyLines:2},{text:'乙\n甲\na\nA'},
    {rows:[{line:'乙',count:3},{line:'甲',count:2}]},{rows:[]},{text:''}])
  assert.deepEqual(replies.map(r=>JSON.parse(r.result.content[0].text)),values)
})

test('invalid parameters and unknown tools do not interrupt later calls',()=>{
  const replies=session(...[undefined,3,'','x'.repeat(16001)].map(text=>call('text_stats',text)),
    call('unknown','x'),call('text_stats','x'))
  for(const reply of replies.slice(0,4))assert.equal(reply.result.isError,true)
  assert.equal(replies[4].error.code,-32602)
  assert.equal(replies[5].result.structuredContent.lines,1)
})
