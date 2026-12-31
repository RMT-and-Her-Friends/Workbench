import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {spawnSync} from 'node:child_process'
import {fileURLToPath} from 'node:url'
import {setUIContributions,pluginViews} from '../../sdk/platform/contributions.js'
import {fieldEditor} from '../../packs/macro/form.js'
import {defaults,parameterView,presetIssue,validateArgs} from '../../packs/macro/fields.js'

const example=new URL('../../packs/examples/file-events/',import.meta.url)
const manifest=JSON.parse(readFileSync(new URL('plugin.json',example),'utf8'))
const {editors,views,toolMetadata}=manifest.extensions['local.rmt.workbench']
const tools=toolMetadata['local.rmt.actions.v1']
const plugin={name:manifest.name,enabled:true,editors,views}
const spec={plugin:plugin.name,group:'external',macro:tools['local/file_label'],parameters:{
  properties:{size:{type:'integer',minimum:10,maximum:48},mode:{type:'string',enum:['name','stem']},
    color:{type:'string'},file:{type:'string'},note:{type:'string',maxLength:500}}
}}
const editor=(key,s=spec,rule=s.parameters.properties[key])=>fieldEditor(s,key,rule)

test('plugin help slots only project bounded text from their own enabled contributor',()=>{
  const view={target:'plugin.details',title:'<b>test</b>',steps:['one',123,'x'.repeat(161)],onclick:'run()'}
  setUIContributions([plugin,{name:'other',enabled:true,views:{label:view}}])
  assert.deepEqual(pluginViews('other','plugin.details'),[{title:view.title,description:'',steps:['one']}])
  assert.deepEqual(pluginViews('other','plugin.sidebar'),[])
  assert.deepEqual(pluginViews(plugin.name,'shell'),[])
  assert.equal(pluginViews(plugin.name,'plugin.sidebar').length,1)
  setUIContributions([{...plugin,enabled:false}])
  assert.deepEqual(pluginViews(plugin.name,'plugin.details'),[])
  assert.deepEqual(pluginViews('other','plugin.details'),[])
})

test('editor IDs and view IDs are local to enabled, compatible plugins and expire on refresh',()=>{
  const other={...spec,plugin:'other'}
  setUIContributions([plugin,{name:'other',enabled:true,editors:{ink:{type:'text'}}}])
  assert.equal(editor('color').type,'color')
  assert.equal(editor('color',other).type,'text')
  assert.equal(parameterView(other).presets.length,0)
  assert.equal(parameterView(spec).presets.length,2)
  for(const catalog of [[],[{...plugin,enabled:false}],[{...plugin,compatible:false}]]){
    setUIContributions(catalog)
    assert.deepEqual(editor('color'),{})
    assert.equal(parameterView(spec).presets.length,0)
  }
  for(const type of ['bindings','rows','multiline','image-picker','window-picker'])
    assert.equal(fieldEditor({macro:{editors:{k:type}}},'k',{}).type,type)
})

test('schema bounds and typed enum values are authoritative, unsupported controls fall back',()=>{
  setUIContributions([plugin])
  assert.deepEqual(editor('size'),{type:'slider',minimum:10,maximum:48,step:1})
  assert.deepEqual(editor('mode').labels,['文件名','不含扩展名'])
  assert.equal(editor('file').type,'path')
  assert.equal(editor('note').type,'multiline')
  for(const rule of [{type:'number'},{type:'string',minimum:1,maximum:2},
    ...[{minimum:48},{minimum:1.5},{maximum:Infinity},{maximum:Number.MAX_SAFE_INTEGER+1},
      {exclusiveMaximum:30},{const:24},{enum:[10,48]}].map(o=>({...spec.parameters.properties.size,...o}))])
    assert.deepEqual(editor('size',spec,rule),{})
  assert.deepEqual(editor('mode',spec,{type:'integer',enum:[1]}),{})
  assert.deepEqual(editor('mode',spec,{type:'integer',enum:[1,2]}).labels,['文件名','不含扩展名'])
  for(const step of [0,-1,0.5,50,NaN,'1']){
    setUIContributions([{...plugin,editors:{fontSize:{type:'slider',step}}}])
    assert.deepEqual(editor('size'),{})
  }
  setUIContributions([{...plugin,editors:{ink:{type:'color',html:'<script>',onclick:'run()'},
    localFile:{type:'script'},'other/secret':{type:'text'},constructor:{type:'text'}}}])
  assert.deepEqual(editor('color'),{type:'color',placeholder:''})
  assert.deepEqual(editor('file'),{})
  for(const id of ['other/secret','constructor','__proto__',[],{}])
    assert.deepEqual(fieldEditor({...spec,macro:{editors:{k:id}}},'k',{type:'string'}),{})
})

test('sections cannot hide unlisted fields, duplicate controls or inject HTML attributes',()=>{
  const view={description:'<b>说明</b>',groups:[
    {title:'首组',fields:['unknown','size','size','color'],onclick:'run()'},
    {title:'空组',fields:['color']},null,{fields:'file'}]}
  setUIContributions([{...plugin,views:{label:view}}])
  const {sections,description}=parameterView(spec)
  assert.equal(description,view.description)
  assert.deepEqual(sections.map(s=>[s.title,s.fields.map(f=>f.key)]),
    [['首组',['size','color']],['其他参数',['mode','file','note']]])
  assert.ok(!Object.hasOwn(sections[0],'onclick'))
})

test('invalid presets are rejected atomically, including variable bindings, constants and hidden cursor',()=>{
  const properties={...spec.parameters.properties,locked:{type:'string',const:'a'},constructor:{type:'string'}}
  const invalid=[{},null,{mode:'invalid'},{size:9},{size:14.5},{size:49},{size:'14'},
    {size:24,cursor:'user'},{file:{$var:'宏.路径'}},{file:{$window:{}}},{note:'x'.repeat(501)},
    {locked:'a'},{constructor:'a'},{size:1e30},{note:['a']},{file:'显示\n隐藏'}]
  setUIContributions([{...plugin,views:{label:{presets:invalid.map(values=>({title:'无效',values}))}}}])
  assert.deepEqual(parameterView({...spec,parameters:{properties}}).presets,[])
})

test('presets cannot overwrite bindings or drafts, or strand a previously active argument',()=>{
  const conditional={...spec,macro:{...spec.macro,fieldWhen:{note:{field:'mode',values:['stem']}}}}
  const values={mode:'name',size:14}
  const step={args:{mode:'stem',note:'保留此项'}}
  assert.ok(presetIssue(step,conditional,values))
  assert.ok(presetIssue({args:{}},conditional,{mode:'name',note:'隐藏项'}))
  assert.ok(presetIssue({args:{size:{$var:'宏.字号'}}},spec,values))
  assert.ok(presetIssue({args:{},drafts:{size:'3e'}},spec,values))
  assert.ok(presetIssue({args:{},disabled:true},spec,values))
  assert.ok(presetIssue({args:{}},{...spec,blocked:true},values))
  assert.equal(presetIssue({args:{file:{$var:'宏.路径'}}},spec,values),'')
  assert.deepEqual(step,{args:{mode:'stem',note:'保留此项'}})
})

test('the packaged example returns label data from explicit inputs and reuses its file editor',()=>{
  setUIContributions([plugin])
  const {values}=parameterView(spec).presets[0]
  const args={...values,file:'C:/demo/report.txt',note:'已整理'}
  const input=[{id:1,method:'tools/list'},{id:2,method:'tools/call',params:{name:'file_label',arguments:args}}]
    .map(q=>JSON.stringify({jsonrpc:'2.0',...q})+'\n').join('')
  const result=spawnSync(process.execPath,[fileURLToPath(new URL('server.mjs',example))],
    {input,encoding:'utf8',windowsHide:true,timeout:5000})
  assert.equal(result.status,0,result.stderr)
  const [list,call]=result.stdout.trim().split('\n').map(line=>JSON.parse(line).result)
  assert.deepEqual(call.structuredContent,{text:'report\n已整理',size:24,color:'#c85036'})
  for(const tool of list.tools){
    const s={...spec,macro:tools['local/'+tool.name],parameters:tool.inputSchema}
    assert.equal(editor('file',s).type,'path')
    if(tool.name==='file_updated')assert.deepEqual(defaults(s),{})
    else {
      assert.deepEqual(defaults(s),{mode:'name',size:14,color:'#5470c6'})
      assert.equal(validateArgs({args},s),'')
      assert.equal(parameterView(s).presets.length,2)
    }
  }
})
