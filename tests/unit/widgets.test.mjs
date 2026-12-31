import test from 'node:test'
import assert from 'node:assert/strict'
import {workbenchViews,renderView} from '../../packs/workbench/views/widgets.js'

const tool = {type:'tool',tool:'local/list'}
const declaration = {target:'workbench.page',title:'清单',blocks:[tool]}
const plugin = {name:'example',stamp:'v1',enabled:true,views:{page:declaration}}
const spec = {group:'external',policyScopes:['view'],plugin:'example',server:'example/local',rawName:'list',
  definition:'full',macroDefinition:'saved',parameters:{type:'object',additionalProperties:false}}
const view = (blocks,tools=[spec]) =>
  workbenchViews([{...plugin,views:{page:{...declaration,blocks}}}],tools)[0]

test('workbench slots are scoped to enabled compatible plugins and only project bounded data',()=>{
  for (const change of [{enabled:1},{enabled:false},{compatible:false},{views:[]}])
    assert.deepEqual(workbenchViews([{...plugin,...change}],[spec]),[])
  const block = {type:'text',text:' <b>文本</b> ',onclick:'run()',style:'x',url:'https://example.org'}
  const views = Object.fromEntries(['A'.repeat(65),'1','constructor','prototype','__proto__','other/page','a.b']
    .map(id=>[id,declaration]))
  views.invalid = {...declaration,target:'plugin.sidebar'}
  views.tooLong = {...declaration,title:'😃'.repeat(31)}
  views.empty = {...declaration,blocks:[null,{type:'html'}, {...block,text:'x'.repeat(2001)}]}
  for (let i=0;i<25;i++) views['page_'+i] = {...declaration,blocks:[block,...Array(31).fill(null),tool]}
  const list = workbenchViews([{...plugin,views},{...plugin,name:'another'}],[spec])
  assert.equal(list.length,25)
  assert.equal(list[0].key,JSON.stringify(['example','page_0']))
  assert.equal(list[23].id,'page_23')
  assert.deepEqual(list[0].blocks,[{type:'text',text:'<b>文本</b>'}])
  assert.equal(list[24].blocks[0].spec,null)
})

test('open targets never cross plugin boundaries and permit forward references',()=>{
  const menu = {...declaration,target:'workbench.sidebar',blocks:['page','foreign','other/page']
    .map(view=>({type:'open',view}))}
  const [sidebar] = workbenchViews([{...plugin,views:{menu,page:{...declaration,target:'workbench.panel'}}},
    {...plugin,name:'other',views:{foreign:declaration}}],[])
  assert.deepEqual(sidebar.blocks.map(b=>[b.title,b.available]),[['清单',true],['foreign',false]])
  let opened
  const root = renderView(sidebar,{open:id=>{ opened=id }})
  assert.equal(opened,undefined)
  assert.equal(root.children[1].disabled,true)
  root.children[0].onclick()
  assert.equal(opened,'page')
})

test('only current, ordinary external tools can bind by exact local service and raw name',()=>{
  for (const change of [{plugin:'other'},{server:'local'},{server:'other/local'},{rawName:'other'},
    {definition:''},{group:'skill'},{group:'desktop'},{enabled:false},{blocked:true},{online:false},
    {policyScopes:undefined},{policyScopes:[]},{policyScopes:['recording']}]) {
    const current = view([tool],[{...spec,...change}])
    assert.equal(current.blocks[0].spec,null)
    const root = renderView(current,{})
    assert.equal(find(root,'run'),undefined)
    assert.equal(find(root,'status').dataset.kind,'unavailable')
  }
  assert.equal(view([tool],[spec,spec]).blocks[0].spec,null)
  assert.equal(view([tool],[]).blocks[0].spec,null)
  assert.equal(view([tool]).blocks[0].spec.definition,'full')
  const self = {...spec,server:plugin.name,rawName:'list/all'}
  assert.equal(view([{...tool,tool:'example/list/all'}],[self]).blocks[0].spec,self)
  for (const name of ['local','/list','local/','local/ list',' local/list','local/'+ 'a'.repeat(251)])
    assert.equal(view([{...tool,tool:name}]),undefined)
})

// Minimal DOM for exercising the event handlers without a WebView or MCP service.
class Element {
  constructor(tag) { this.tag=tag; this.dataset={}; this.children=[]; this.value='' }
  append(...nodes) { this.children.push(...nodes) }
  replaceChildren(...nodes) { this.children=nodes }
  setAttribute(key,value) { this[key]=value }
  set textContent(value) { this.replaceChildren(value) }
  get textContent() { return this.children.map(n=>n.textContent??n).join('') }
}
globalThis.document = {createElement:tag=>new Element(tag)}
globalThis.Option = class extends Element {
  constructor(label,value) { super('option'); this.append(label); this.value=value }
}
function nodes(node) {
  return node instanceof Element ? [node,...node.children.flatMap(nodes)] : []
}
const find = (root,role)=>nodes(root).find(e=>e.dataset.role==='widget-'+role)
const field = (root,key)=>nodes(root).find(e=>e.dataset.field===key)

test('execution is explicit, sends visible typed values only and retains the manifest block index',async()=>{
  const parameters = {type:'object',required:['text'],properties:{
    text:{type:'string',maxLength:5},count:{type:'integer',minimum:1},flag:{type:'boolean'},
    mode:{enum:['a',0]},details:{type:'object'},empty:{type:'string'}
  }}
  const calls = []
  const current = view([null,{...tool,args:{hidden:123},onclick:'run()'}],[{...spec,parameters}])
  const root = renderView(current,{execute:async request=>{
    calls.push(request)
    return {rows:[{item:'<img>',count:2}]}
  }})
  const run = find(root,'run')
  assert.equal(calls.length,0)
  assert.equal(field(root,'text').tag,'textarea')
  await run.onclick()
  assert.equal(find(root,'status').dataset.kind,'error')
  field(root,'text').value='a\n😃'
  field(root,'flag').value='1'
  field(root,'mode').value='1'
  field(root,'details').value='{"x":2}'
  for (const v of ['0','1.5','NaN','1e999','9007199254740993']) {
    field(root,'count').value=v
    await run.onclick()
    assert.equal(calls.length,0)
  }
  field(root,'count').value='2'
  const pending = run.onclick()
  assert.equal(run.disabled,true)
  await Promise.all([pending,run.onclick()])
  assert.deepEqual(calls,[{block:1,definition:'full',args:{text:'a\n😃',count:2,flag:false,mode:0,details:{x:2}}}])
  assert.equal(find(root,'status').dataset.kind,'success')
  assert.equal(find(root,'result').children[0].tag,'table')
  assert.match(find(root,'result').textContent,/<img>/)
  assert.equal(nodes(root).some(e=>e.tag==='img'),false)
})

test('complex inputs remain visible, stale results clear on retry, and failure permits a new run',async()=>{
  const current = view([tool],[{...spec,parameters:{oneOf:[{required:['x']}]}}])
  const root = renderView(current,{execute:async ({args})=>{
    if (!args.x) throw new Error('工具已停止')
    return args.x===1 ? {lines:2,characters:3} : {text:'a\nb'}
  }})
  const run = find(root,'run'),result = find(root,'result'),json = field(root,'参数')
  json.value='{"nested":[1e999]}'
  await run.onclick()
  assert.match(find(root,'status').textContent,/数字超出/)
  json.value='{"x":1}'
  await run.onclick()
  assert.equal(result.children[0].tag,'dl')
  json.value='{}'
  await run.onclick()
  assert.equal(result.children.length,0)
  assert.equal(find(root,'status').textContent,'工具已停止')
  assert.equal(run.disabled,false)
  json.value='{"x":2}'
  await run.onclick()
  assert.equal(result.textContent,'a\nb')
})
